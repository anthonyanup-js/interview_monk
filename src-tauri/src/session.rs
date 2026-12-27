use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::answer::{
    self, AnswerErrorCode, AnswerImage, AnswerPlan, AnswerTimeline, AnswerTransport, StreamOutcome,
    StreamStatus,
};
use crate::automation;
use crate::catalog::{AnswerProvider, ModelInfo, VisionCapability};
use crate::context::{
    self, BuiltContext, ContextError, ContextSource, DispatchQuestion, TRUSTED_ANSWER_INSTRUCTIONS,
};
use crate::detection::{self, AutoThreading, DetectorSettings, HoldKind};
use crate::glossary::Glossary;
use crate::interview::{
    ContextScope, InterviewType, ProjectDetail, ProjectSummary, TranscriptionLanguageConfig,
};
use crate::listening::{self, ListeningSnapshot, ListeningState};
use crate::metrics::{
    self, DispatchTimingInput, MetricsState, ProviderUsage, SampleContext, SampleInput,
    SampleTiming, SessionUsageSnapshot, TimingSnapshot,
};
use crate::screenshot::{self, ScreenCaptureErrorKind, ScreenSourceKind};
use crate::setup;
use crate::state::AppState;
use crate::vault;

pub const MAX_QUESTION_BYTES: usize = 32 * 1024;
pub const MAX_NOTE_BYTES: usize = 1000;
pub const MAX_ANSWER_BYTES: usize = 256 * 1024;
pub const SESSION_MEMORY_WARN_BYTES: usize = 4 * 1024 * 1024;
pub const SESSION_MEMORY_LIMIT_BYTES: usize = 6 * 1024 * 1024;
pub const MAX_CORRECTION_BYTES: usize = 1000;

const DATABASE_TERMS: &[(&str, &str)] = &[
    ("postgresql", "PostgreSQL"),
    ("postgres", "PostgreSQL"),
    ("mysql", "MySQL"),
    ("mariadb", "MariaDB"),
    ("mongodb", "MongoDB"),
    ("mongo", "MongoDB"),
    ("redis", "Redis"),
    ("sqlite", "SQLite"),
    ("sql server", "SQL Server"),
    ("mssql", "SQL Server"),
    ("oracle", "Oracle Database"),
    ("dynamodb", "DynamoDB"),
    ("cassandra", "Cassandra"),
    ("elasticsearch", "Elasticsearch"),
    ("cockroachdb", "CockroachDB"),
    ("firestore", "Firestore"),
];

const LANGUAGE_ALIASES: &[(&str, &[&str])] = &[
    ("Python 3", &["python 3", "python3"]),
    ("Python", &["python"]),
    ("JavaScript", &["javascript", "js"]),
    ("TypeScript", &["typescript", "ts"]),
    ("C++", &["c++", "cpp"]),
    ("C#", &["c#", "csharp"]),
    ("Java", &["java"]),
    ("Kotlin", &["kotlin"]),
    ("Swift", &["swift"]),
    ("Go", &["golang", "go"]),
    ("Rust", &["rust"]),
    ("Ruby", &["ruby"]),
    ("PHP", &["php"]),
    ("SQL", &["sql"]),
    ("C", &["c"]),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseMode {
    #[default]
    Auto,
    Hint,
    Approach,
    BothSolutions,
    CodeOnly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeminiThinkingSetting {
    #[default]
    ProviderDefault,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptStatus {
    Starting,
    Streaming,
    Completed,
    Stopped,
    Failed,
    Incomplete,
}

impl AttemptStatus {
    fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Streaming)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOrigin {
    Provider,
    LocalNotice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteSource {
    Typed,
    ConfirmedSuggestion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalNoticeKind {
    SpokenUnknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordSource {
    TypedMessage,
    SpeechDraft,
    ISaidNote,
    ProjectCorrection,
    SpeechTranscript,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordState {
    Committed,
    Removed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub record_id: String,
    pub session_id: u64,
    pub sequence: u64,
    pub source: RecordSource,
    pub text: String,
    pub revision: u64,
    pub state: RecordState,
    pub linked_question_id: Option<String>,
    pub linked_record_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ISaidNote {
    pub record_id: String,
    pub question_id: String,
    pub text: String,
    pub source: NoteSource,
    pub linked_attempt_id: Option<String>,
    pub identical_to_suggestion: bool,
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedCodeSnippet {
    pub source_question_id: String,
    pub source_attempt_id: String,
    pub block_index: usize,
    pub language: Option<String>,
    pub code: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptTiming {
    pub request_started_at_session_ms: Option<u64>,
    pub first_visible_text_ms: Option<u64>,
    pub first_code_line_ms: Option<u64>,
    pub total_ms: Option<u64>,
    pub approved_at_session_ms: Option<u64>,
    pub context_ready_at_session_ms: Option<u64>,
    pub dispatch_at_session_ms: Option<u64>,
    pub first_visible_received_at_session_ms: Option<u64>,
    pub first_code_line_received_at_session_ms: Option<u64>,
    pub first_closed_code_block_at_session_ms: Option<u64>,
    pub first_ui_render_at_session_ms: Option<u64>,
    pub ui_render_uncertainty_ms: Option<u64>,
    pub terminal_at_session_ms: Option<u64>,
    pub final_transcript_at_session_ms: Option<u64>,
    pub estimated_last_word_end_session_ms: Option<u64>,
    pub decision_start_at_session_ms: Option<u64>,
    pub decision_ready_at_session_ms: Option<u64>,
    pub guard_end_at_session_ms: Option<u64>,
    pub guard_ms: Option<u64>,
    pub queue_enter_at_session_ms: Option<u64>,
    pub queue_exit_at_session_ms: Option<u64>,
    pub first_useful_text_received_at_session_ms: Option<u64>,
    pub first_useful_kind: Option<String>,
    pub compact_context: bool,
    pub estimated_input_tokens: u64,
    pub image_estimated_tokens: Option<u64>,
    pub decision_requests: u32,
    pub provisional_reused: bool,
    pub route: Option<String>,
    pub connection_reused: Option<bool>,
    pub unfinished_code_block: bool,
    pub input_type: Option<String>,
    pub queued: bool,
    pub scope_at_dispatch: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerAttempt {
    pub id: String,
    pub sequence: u64,
    pub status: AttemptStatus,
    pub text: String,
    pub delta_seq: u64,
    pub error_code: Option<AnswerErrorCode>,
    pub message: Option<String>,
    pub retry_after_secs: Option<u64>,
    pub retry_available_at_ms: Option<u64>,
    pub context_changed: bool,
    pub origin: AttemptOrigin,
    pub response_mode: ResponseMode,
    pub language_preference: Option<String>,
    pub provider: Option<AnswerProvider>,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub prefer_low_latency: bool,
    pub gemini_thinking: GeminiThinkingSetting,
    pub sources: Vec<ContextSource>,
    pub timing: AttemptTiming,
    pub usage: Option<ProviderUsage>,
    pub automatic: bool,
    #[serde(skip)]
    pub context_revision: u64,
    #[serde(skip)]
    pub operation_id: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotMarker {
    pub width: u32,
    pub height: u32,
    pub mime_type: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionRecord {
    pub id: String,
    pub record_id: String,
    pub sequence: u64,
    pub topic_id: String,
    pub reply_to_ids: Vec<String>,
    pub text: String,
    pub language_preference: Option<String>,
    pub response_mode: ResponseMode,
    pub linked_snippet: Option<LinkedCodeSnippet>,
    pub note: Option<ISaidNote>,
    pub attempts: Vec<AnswerAttempt>,
    pub local_notice: Option<LocalNoticeKind>,
    pub withdrawn: bool,
    pub screenshot: Option<ScreenshotMarker>,
    pub missed_by_user: bool,
}

impl QuestionRecord {
    pub fn active_attempt_automatic(&self) -> bool {
        self.attempts
            .last()
            .map(|attempt| attempt.automatic && attempt.status.is_active())
            .unwrap_or(false)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCorrection {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub text: String,
    pub original_passage: String,
}

#[derive(Clone, Debug)]
pub struct LinkedText {
    pub record_id: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct LinkedAttemptRef {
    pub question_id: String,
    pub attempt_id: String,
}

#[derive(Clone, Debug)]
pub struct ProblemRecord {
    pub topic_id: String,
    pub version: u64,
    pub original_task: Option<LinkedText>,
    pub constraints: Vec<LinkedText>,
    pub selected_language: Option<String>,
    pub signature: Option<LinkedText>,
    pub examples: Vec<LinkedText>,
    pub input_limits: Vec<LinkedText>,
    pub partial_solution: Option<LinkedText>,
    pub last_completed_draft: Option<LinkedAttemptRef>,
    pub confirmed_corrections: Vec<LinkedText>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicSummary {
    pub id: String,
    pub question_id: String,
    pub version: u64,
    pub preview: String,
    pub selected_language: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RecapEntry {
    pub question_id: String,
    pub attempt_id: String,
    // Only a shortened entry depends on the remaining budget.
    pub clipped_at: Option<u64>,
    pub text: String,
    pub tokens: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ContextCache {
    pub stable_parts: Vec<String>,
    pub stable_tokens: u64,
    pub recap_text: String,
    pub recap_tokens: u64,
    pub recap_entries: Vec<RecapEntry>,
    pub context_revision: u64,
}

pub struct ActiveAnswer {
    pub question_id: String,
    pub attempt_id: String,
    pub operation_id: u64,
    pub cancel_tx: watch::Sender<bool>,
}

pub struct CachedTransport {
    pub credential_revision: u64,
    pub transport: Arc<AnswerTransport>,
}

pub struct PendingScreenshot {
    pub revision: u64,
    pub source_id: String,
    pub source_name: String,
    pub source_kind: ScreenSourceKind,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub preparation_ms: u64,
}

pub struct Session {
    pub id: u64,
    pub setup_generation: u64,
    pub profile_key: String,
    pub profile_display_name: String,
    pub provider: AnswerProvider,
    pub model: ModelInfo,
    pub credential_revision: u64,
    pub interview_type: InterviewType,
    pub context_scope: ContextScope,
    pub transcription_language: TranscriptionLanguageConfig,
    pub detector: DetectorSettings,
    pub gemini_key_configured: bool,
    pub gemini_credential_revision: u64,
    pub spoken_language: String,
    pub glossary: Glossary,
    pub listening: ListeningState,
    pub resume_text: Option<String>,
    pub jd_text: Option<String>,
    pub resume_summary: Option<String>,
    pub jd_summary: Option<String>,
    pub resume_index: Option<crate::interview::ResumeIndex>,
    pub selected_project_id: Option<String>,
    pub project_tech_choices: HashMap<String, String>,
    pub corrections: Vec<ProjectCorrection>,
    pub active_topic_id: Option<String>,
    pub topics: HashMap<String, ProblemRecord>,
    pub topic_order: Vec<String>,
    pub questions: Vec<QuestionRecord>,
    pub records: Vec<Record>,
    pub code_language_preference: Option<String>,
    pub response_override: ResponseMode,
    pub prefer_low_latency: bool,
    pub gemini_thinking: GeminiThinkingSetting,
    pub active_answer: Option<ActiveAnswer>,
    pub revision: u64,
    pub context_revision: u64,
    pub manual_context_epoch: u64,
    pub claimed_submissions: HashSet<String>,
    pub next_question_seq: u64,
    pub next_attempt_seq: u64,
    pub next_topic_seq: u64,
    pub next_record_seq: u64,
    pub next_operation_id: u64,
    pub next_correction_seq: u64,
    pub started_at: Instant,
    pub cache: ContextCache,
    pub transports: HashMap<AnswerProvider, CachedTransport>,
    pub grounding_conflict_ack: Option<String>,
    pub transcript_queue_paused: bool,
    pub automation_held: bool,
    pub metrics: MetricsState,
    pub screenshot: Option<PendingScreenshot>,
    pub screenshot_revision: u64,
    pub screenshot_capture_open: bool,
    pub screenshot_capture_cancel: Option<Arc<AtomicBool>>,
}

#[derive(Default)]
pub struct SessionStore {
    pub next_session_id: u64,
    pub active: Option<Session>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryUsage {
    pub used_bytes: usize,
    pub warn_bytes: usize,
    pub limit_bytes: usize,
    pub warning: bool,
    pub exceeded: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroundingConflict {
    pub project_id: String,
    pub project_name: String,
    pub resume_label: String,
    pub resume_passage: String,
    pub documented_technologies: Vec<String>,
    pub documented_technology: String,
    pub note_question_id: String,
    pub note_label: String,
    pub note_text: String,
    pub acknowledged: bool,
    pub fingerprint: String,
    pub clarification_draft: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundingPromptKind {
    ReplyTo,
    ProjectChoice,
    TechnologyChoice,
    AskDatabase,
    Conflict,
    ScopeChoice,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroundingPrompt {
    pub kind: GroundingPromptKind,
    pub message: String,
    pub project_choices: Vec<ProjectSummary>,
    pub technology_choices: Vec<String>,
    pub project_id: Option<String>,
    pub note_question_id: Option<String>,
    pub conflict: Option<GroundingConflict>,
    pub topics: Vec<TopicSummary>,
}

impl GroundingPrompt {
    fn empty(kind: GroundingPromptKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            project_choices: Vec::new(),
            technology_choices: Vec::new(),
            project_id: None,
            note_question_id: None,
            conflict: None,
            topics: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SendStatus {
    Accepted,
    NeedsReplyTo,
    NeedsProjectChoice,
    NeedsTechnologyChoice,
    NeedsDatabaseClarification,
    NeedsConflictResolution,
    NeedsScopeChoice,
    MemoryLimit,
    Drafted,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendQuestionOutcome {
    pub status: SendStatus,
    pub message: Option<String>,
    pub prompt: Option<GroundingPrompt>,
}

impl SendQuestionOutcome {
    fn accepted() -> Self {
        Self {
            status: SendStatus::Accepted,
            message: None,
            prompt: None,
        }
    }

    fn prompt(status: SendStatus, prompt: GroundingPrompt) -> Self {
        Self {
            status,
            message: Some(prompt.message.clone()),
            prompt: Some(prompt),
        }
    }

    fn memory_limit(message: String) -> Self {
        Self {
            status: SendStatus::MemoryLimit,
            message: Some(message),
            prompt: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotPreviewInfo {
    pub revision: u64,
    pub source_name: String,
    pub source_kind: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub byte_size: usize,
    pub estimated_image_tokens: u64,
    pub preparation_ms: u64,
    pub vision_capability: String,
    pub compatible: bool,
    pub compatibility_message: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotBeginResponse {
    pub revision: u64,
    pub snapshot: SessionSnapshot,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotCaptureResponse {
    pub revision: u64,
    pub snapshot: SessionSnapshot,
    pub preview_data_url: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionClockSync {
    pub session_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub session_id: u64,
    pub revision: u64,
    pub setup_generation: u64,
    pub credential_revision: u64,
    pub profile_display_name: String,
    pub provider: AnswerProvider,
    pub model: ModelInfo,
    pub interview_type: InterviewType,
    pub context_scope: ContextScope,
    pub spoken_language: String,
    pub code_language_preference: Option<String>,
    pub response_override: ResponseMode,
    pub prefer_low_latency: bool,
    pub gemini_thinking: GeminiThinkingSetting,
    pub gemini_thinking_supported: bool,
    pub active_attempt_id: Option<String>,
    pub questions: Vec<QuestionRecord>,
    pub topics: Vec<TopicSummary>,
    pub active_topic_id: Option<String>,
    pub projects: Vec<ProjectSummary>,
    pub selected_project_id: Option<String>,
    pub selected_project_technology: Option<String>,
    pub corrections: Vec<ProjectCorrection>,
    pub grounding_conflict: Option<GroundingConflict>,
    pub memory: MemoryUsage,
    pub automation_held: bool,
    pub listening: ListeningSnapshot,
    pub screenshot: Option<ScreenshotPreviewInfo>,
    pub usage: SessionUsageSnapshot,
    pub timing: TimingSnapshot,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionReviewDocuments {
    pub resume_text: String,
    pub job_description_text: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyTargetInput {
    pub new_topic: bool,
    pub topic_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedCodeRef {
    pub question_id: String,
    pub attempt_id: String,
    pub block_index: usize,
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AnswerChannelEvent {
    Accepted {
        snapshot: SessionSnapshot,
    },
    Delta {
        #[serde(rename = "sessionId")]
        session_id: u64,
        #[serde(rename = "questionId")]
        question_id: String,
        #[serde(rename = "attemptId")]
        attempt_id: String,
        #[serde(rename = "operationId")]
        operation_id: u64,
        seq: u64,
        delta: String,
    },
    Done {
        #[serde(rename = "sessionId")]
        session_id: u64,
        snapshot: SessionSnapshot,
    },
}

pub(crate) fn lock_store(state: &AppState) -> std::sync::MutexGuard<'_, SessionStore> {
    state
        .session
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_setup(state: &AppState) -> std::sync::MutexGuard<'_, setup::SetupState> {
    state
        .setup
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn session_mut<'a>(
    store: &'a mut SessionStore,
    session_id: u64,
    base_revision: Option<u64>,
) -> Result<&'a mut Session, String> {
    let session = store
        .active
        .as_mut()
        .ok_or_else(|| "No active session.".to_string())?;
    if session.id != session_id {
        return Err("The session changed before the request completed.".to_string());
    }
    if let Some(revision) = base_revision {
        if session.revision != revision {
            return Err(
                "The session changed. Review the latest state and try again.".to_string(),
            );
        }
    }
    Ok(session)
}

pub(crate) fn bump_revision(session: &mut Session) {
    let next = session.revision.wrapping_add(1);
    session.revision = if next == 0 { 1 } else { next };
}

fn bump_context_revision(session: &mut Session) {
    let next = session.context_revision.wrapping_add(1);
    session.context_revision = if next == 0 { 1 } else { next };
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn preview_text(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let mut result: String = collapsed.chars().take(max_chars).collect();
    result.push('…');
    result
}

pub fn gemini_supports_lower_thinking(model: &ModelInfo) -> bool {
    model.provider == AnswerProvider::Gemini
        && matches!(
            model.id.as_str(),
            "gemini-4-hydrogen"
                | "gemini-3.1-flash-lite"
                | "gemini-3.8-flash"
                | "gemini-3.6-flash"
                | "gemini-3.5-flash"
                | "gemini-3.1-pro-preview"
                | "gemini-3-flash-preview"
        )
}

fn project_summaries(session: &Session) -> Vec<ProjectSummary> {
    let Some(index) = session.resume_index.as_ref() else {
        return Vec::new();
    };
    let Some(source_text) = session.resume_text.as_deref() else {
        return Vec::new();
    };
    index
        .all_project_details(source_text)
        .into_iter()
        .map(|detail| ProjectSummary {
            id: detail.id,
            name: detail.name,
            dates: detail.dates,
            technologies: detail.technologies,
        })
        .collect()
}

fn selected_project_detail(session: &Session) -> Option<ProjectDetail> {
    let index = session.resume_index.as_ref()?;
    let source = session.resume_text.as_deref()?;
    let id = session.selected_project_id.as_deref()?;
    index.project_detail(id, source)
}

fn topic_summaries(session: &Session) -> Vec<TopicSummary> {
    session
        .topic_order
        .iter()
        .filter_map(|topic_id| {
            let problem = session.topics.get(topic_id)?;
            let original = problem.original_task.as_ref();
            Some(TopicSummary {
                id: topic_id.clone(),
                question_id: original.map(|entry| entry.record_id.clone()).unwrap_or_default(),
                version: problem.version,
                preview: original
                    .map(|entry| preview_text(entry.text.as_str(), 110))
                    .unwrap_or_else(|| "Problem".to_string()),
                selected_language: problem.selected_language.clone(),
            })
        })
        .collect()
}

pub fn compute_memory_usage(session: &Session) -> MemoryUsage {
    let mut used = 0usize;
    if let Some(resume) = &session.resume_text {
        used = used.saturating_add(resume.len());
    }
    if let Some(jd) = &session.jd_text {
        used = used.saturating_add(jd.len());
    }
    if let Some(summary) = &session.resume_summary {
        used = used.saturating_add(summary.len());
    }
    if let Some(summary) = &session.jd_summary {
        used = used.saturating_add(summary.len());
    }
    for question in &session.questions {
        used = used.saturating_add(question.text.len());
        if let Some(snippet) = &question.linked_snippet {
            used = used.saturating_add(snippet.code.len());
            if let Some(language) = &snippet.language {
                used = used.saturating_add(language.len());
            }
        }
        if let Some(note) = &question.note {
            used = used.saturating_add(note.text.len());
        }
        for attempt in &question.attempts {
            used = used.saturating_add(attempt.text.len());
            for source in &attempt.sources {
                used = used.saturating_add(source.label.len());
                used = used.saturating_add(source.exact_text.len());
            }
        }
    }
    for correction in &session.corrections {
        used = used.saturating_add(correction.text.len());
        used = used.saturating_add(correction.original_passage.len());
        used = used.saturating_add(correction.project_name.len());
    }
    for record in &session.records {
        if matches!(record.source, RecordSource::SpeechTranscript) {
            used = used.saturating_add(record.text.len());
        }
    }
    for problem in session.topics.values() {
        if let Some(original) = &problem.original_task {
            used = used.saturating_add(original.text.len());
        }
        for entry in problem
            .constraints
            .iter()
            .chain(problem.examples.iter())
            .chain(problem.input_limits.iter())
            .chain(problem.confirmed_corrections.iter())
        {
            used = used.saturating_add(entry.text.len());
        }
        if let Some(signature) = &problem.signature {
            used = used.saturating_add(signature.text.len());
        }
        if let Some(partial) = &problem.partial_solution {
            used = used.saturating_add(partial.text.len());
        }
    }
    used = used.saturating_add(session.listening.memory_bytes());
    used = used.saturating_add(session.glossary.suggestion_bytes());
    if let Some(screenshot) = &session.screenshot {
        used = used.saturating_add(screenshot.bytes.len());
        used = used.saturating_add(screenshot.source_name.len());
    }
    MemoryUsage {
        used_bytes: used,
        warn_bytes: SESSION_MEMORY_WARN_BYTES,
        limit_bytes: SESSION_MEMORY_LIMIT_BYTES,
        warning: used >= SESSION_MEMORY_WARN_BYTES,
        exceeded: used >= SESSION_MEMORY_LIMIT_BYTES,
    }
}

fn screenshot_preview_info(session: &Session) -> Option<ScreenshotPreviewInfo> {
    let pending = session.screenshot.as_ref()?;
    let (vision_capability, compatibility, compatibility_message) = match session.model.vision {
        VisionCapability::Supported => ("supported", true, None),
        VisionCapability::Unsupported => (
            "unsupported",
            false,
            Some(
                "The selected model does not support image input. Choose a compatible model or remove the screenshot before sending."
                    .to_string(),
            ),
        ),
        VisionCapability::Unknown => (
            "unknown",
            true,
            Some(
                "The catalog does not list image support for this model. If the provider rejects it, choose another compatible model."
                    .to_string(),
            ),
        ),
    };
    Some(ScreenshotPreviewInfo {
        revision: pending.revision,
        source_name: pending.source_name.clone(),
        source_kind: match pending.source_kind {
            ScreenSourceKind::Display => "display".to_string(),
            ScreenSourceKind::Window => "window".to_string(),
        },
        mime_type: pending.mime_type.clone(),
        width: pending.width,
        height: pending.height,
        byte_size: pending.bytes.len(),
        estimated_image_tokens: screenshot::estimated_image_tokens(pending.width, pending.height),
        preparation_ms: pending.preparation_ms,
        vision_capability: vision_capability.to_string(),
        compatible: compatibility,
        compatibility_message,
    })
}

pub fn snapshot_of(session: &Session) -> SessionSnapshot {
    let projects = project_summaries(session);
    let selected_project_technology = session
        .selected_project_id
        .as_ref()
        .and_then(|id| session.project_tech_choices.get(id).cloned());
    let grounding_conflict = compute_grounding_conflict(session);
    SessionSnapshot {
        session_id: session.id,
        revision: session.revision,
        setup_generation: session.setup_generation,
        credential_revision: session.credential_revision,
        profile_display_name: session.profile_display_name.clone(),
        provider: session.provider,
        model: session.model.clone(),
        interview_type: session.interview_type,
        context_scope: session.context_scope,
        spoken_language: session.spoken_language.clone(),
        code_language_preference: session.code_language_preference.clone(),
        response_override: session.response_override,
        prefer_low_latency: session.prefer_low_latency,
        gemini_thinking: session.gemini_thinking,
        gemini_thinking_supported: gemini_supports_lower_thinking(&session.model)
            && session.provider == AnswerProvider::Gemini,
        active_attempt_id: session
            .active_answer
            .as_ref()
            .map(|active| active.attempt_id.clone()),
        questions: session.questions.clone(),
        topics: topic_summaries(session),
        active_topic_id: session.active_topic_id.clone(),
        projects,
        selected_project_id: session.selected_project_id.clone(),
        selected_project_technology,
        corrections: session.corrections.clone(),
        grounding_conflict,
        memory: compute_memory_usage(session),
        automation_held: session.automation_held,
        listening: session.listening.snapshot(),
        screenshot: screenshot_preview_info(session),
        usage: metrics::session_usage_snapshot(session),
        timing: metrics::session_timing_snapshot(session),
    }
}

fn find_attempt_mut<'a>(
    session: &'a mut Session,
    question_id: &str,
    attempt_id: &str,
) -> Option<&'a mut AnswerAttempt> {
    session
        .questions
        .iter_mut()
        .find(|question| question.id == question_id)?
        .attempts
        .iter_mut()
        .find(|attempt| attempt.id == attempt_id)
}

fn mark_active_attempt_context_changed(session: &mut Session) {
    let active_ids = session
        .active_answer
        .as_ref()
        .map(|active| (active.question_id.clone(), active.attempt_id.clone()));
    if let Some((question_id, attempt_id)) = active_ids {
        if let Some(attempt) = find_attempt_mut(session, &question_id, &attempt_id) {
            attempt.context_changed = true;
        }
        clear_problem_draft_reference(session, &question_id, &attempt_id);
    }
}

fn clear_problem_draft_reference(session: &mut Session, question_id: &str, attempt_id: &str) {
    for problem in session.topics.values_mut() {
        if let Some(reference) = &problem.last_completed_draft {
            if reference.question_id == question_id && reference.attempt_id == attempt_id {
                problem.last_completed_draft = None;
            }
        }
    }
}

fn invalidate_context_after_change(session: &mut Session, mark_active: bool) {
    if mark_active {
        mark_active_attempt_context_changed(session);
    }
    automation::invalidate_pending(
        session,
        "Session context changed; pending automatic work was invalidated. Fresh speech is required.",
    );
    session.manual_context_epoch = session.manual_context_epoch.wrapping_add(1).max(1);
    bump_context_revision(session);
    context::refresh_cache(session);
}

pub fn looks_like_personal(text: &str) -> bool {
    looks_personal_question(text)
}

pub(crate) fn add_speech_transcript_record(session: &mut Session, text: String) {
    let record_id = add_record(
        session,
        RecordSource::SpeechTranscript,
        text,
        None,
        None,
    );
    let _ = record_id;
}

fn token_char(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '#' | '+')
}

fn contains_term_with_boundary(lower_text: &str, term: &str) -> bool {
    let mut search_start = 0usize;
    while let Some(relative) = lower_text[search_start..].find(term) {
        let start = search_start + relative;
        let end = start + term.len();
        let before_ok = lower_text[..start]
            .chars()
            .next_back()
            .map(|character| !token_char(character))
            .unwrap_or(true);
        let after_ok = lower_text[end..]
            .chars()
            .next()
            .map(|character| !token_char(character))
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        search_start = start + term.len();
        if search_start >= lower_text.len() {
            break;
        }
    }
    false
}

fn canonical_database_terms(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut terms = Vec::new();
    for (alias, canonical) in DATABASE_TERMS {
        if contains_term_with_boundary(&lower, alias) {
            if !terms
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(canonical))
            {
                terms.push((*canonical).to_string());
            }
        }
    }
    terms
}

fn database_word_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:database|databases|db|sql|nosql)\b").expect("database regex")
    })
}

fn personal_cue_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:your|yours|yourself|you|you've|youre|why that|why this|which one)\b")
            .expect("personal cue regex")
    })
}

fn why_that_database_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\bwhy\s+(?:that|this)\s+(?:database|db)\b")
            .expect("why database regex")
    })
}

fn is_personal_database_question(text: &str) -> bool {
    let has_database =
        !canonical_database_terms(text).is_empty() || database_word_regex().is_match(text);
    if !has_database {
        return false;
    }
    personal_cue_regex().is_match(text) || why_that_database_regex().is_match(text)
}

fn what_did_you_say_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\bwhat did (?:you|we) just (?:tell|say)(?: us)?\b")
            .expect("what did you say regex")
    })
}

fn is_what_did_you_say_question(text: &str) -> bool {
    what_did_you_say_regex().is_match(text)
}

fn looks_personal_question(text: &str) -> bool {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:your|yours|yourself|you've|youre|you're|your own|(?:why|how|what|which)\s+[^.!?\n]{0,40}\bdid you\b|did you\b|have you\b|tell me about (?:a time|yourself|a project|when you|your)\b|describe a (?:time|situation|project)\b|give an example of (?:a time|when)\b|what was your\b|walk me through your\b)",
        )
        .expect("personal question regex")
    });
    regex.is_match(text)
}

fn note_database_terms(note: &ISaidNote) -> Vec<String> {
    canonical_database_terms(note.text.as_str())
}

fn latest_database_note(session: &Session) -> Option<(&QuestionRecord, &ISaidNote, Vec<String>)> {
    let mut result = None;
    for question in &session.questions {
        if let Some(note) = &question.note {
            let terms = note_database_terms(note);
            if !terms.is_empty() {
                result = Some((question, note, terms));
            }
        }
    }
    result
}

fn effective_project_dbs(session: &Session, detail: &ProjectDetail) -> Vec<String> {
    let mut correction_terms: Vec<String> = Vec::new();
    for correction in &session.corrections {
        if correction.project_id == detail.id {
            for term in canonical_database_terms(correction.text.as_str()) {
                if !correction_terms
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(term.as_str()))
                {
                    correction_terms.push(term);
                }
            }
        }
    }
    if !correction_terms.is_empty() {
        return correction_terms;
    }
    let mut terms: Vec<String> = Vec::new();
    for technology in &detail.technologies {
        for term in canonical_database_terms(technology.as_str()) {
            if !terms
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(term.as_str()))
            {
                terms.push(term);
            }
        }
    }
    for term in canonical_database_terms(detail.passage.as_str()) {
        if !terms
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(term.as_str()))
        {
            terms.push(term);
        }
    }
    terms
}

fn sha256_hex(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

fn conflict_fingerprint(
    project_id: &str,
    project_dbs: &[String],
    note_question_id: &str,
    note: &ISaidNote,
    note_terms: &[String],
) -> String {
    let dbs = project_dbs.join(",");
    let terms = note_terms.join(",");
    let note_revision = note.revision.to_string();
    sha256_hex(&[
        project_id,
        dbs.as_str(),
        note_question_id,
        note_revision.as_str(),
        note.text.as_str(),
        terms.as_str(),
    ])
}

fn compute_conflict_for_detail(
    session: &Session,
    detail: &ProjectDetail,
) -> Option<GroundingConflict> {
    let project_dbs = effective_project_dbs(session, detail);
    if project_dbs.is_empty() {
        return None;
    }
    let (question, note, note_terms) = latest_database_note(session)?;
    let conflicting: Vec<String> = note_terms
        .iter()
        .filter(|term| {
            !project_dbs
                .iter()
                .any(|documented| documented.eq_ignore_ascii_case(term.as_str()))
        })
        .cloned()
        .collect();
    if conflicting.is_empty() {
        return None;
    }
    let fingerprint = conflict_fingerprint(
        detail.id.as_str(),
        project_dbs.as_slice(),
        question.id.as_str(),
        note,
        note_terms.as_slice(),
    );
    let acknowledged = session.grounding_conflict_ack.as_deref() == Some(fingerprint.as_str());
    let documented_technology = project_dbs.join(", ");
    Some(GroundingConflict {
        project_id: detail.id.clone(),
        project_name: detail.name.clone(),
        resume_label: format!("Résumé · {}", detail.name),
        resume_passage: detail.passage.clone(),
        documented_technologies: project_dbs,
        documented_technology: documented_technology.clone(),
        note_question_id: question.id.clone(),
        note_label: format!("I said · {}", question.id),
        note_text: note.text.clone(),
        acknowledged,
        fingerprint,
        clarification_draft: format!(
            "To clarify my experience: my résumé lists {} for {}, while my I said note says \"{}\". Please use the confirmed wording for what I said and do not invent undocumented reasons.",
            documented_technology, detail.name, note.text
        ),
    })
}

pub fn compute_grounding_conflict(session: &Session) -> Option<GroundingConflict> {
    let detail = selected_project_detail(session)?;
    compute_conflict_for_detail(session, &detail)
}

fn latest_suggestion_with_database(session: &Session) -> Option<(String, String, Vec<String>)> {
    for question in session.questions.iter().rev() {
        for attempt in question.attempts.iter().rev() {
            if attempt.origin == AttemptOrigin::Provider
                && attempt.status == AttemptStatus::Completed
                && !attempt.context_changed
            {
                let terms = canonical_database_terms(attempt.text.as_str());
                if !terms.is_empty() {
                    return Some((question.id.clone(), attempt.id.clone(), terms));
                }
            }
        }
    }
    None
}

struct GroundingAnalysis {
    prompt: Option<GroundingPrompt>,
    auto_project_id: Option<String>,
}

fn projects_for_choice(details: &[ProjectDetail]) -> Vec<ProjectSummary> {
    details
        .iter()
        .map(|detail| ProjectSummary {
            id: detail.id.clone(),
            name: detail.name.clone(),
            dates: detail.dates.clone(),
            technologies: detail.technologies.clone(),
        })
        .collect()
}

fn analyze_grounding(session: &Session, text: &str) -> GroundingAnalysis {
    if session.context_scope != ContextScope::InterviewContext {
        return GroundingAnalysis {
            prompt: None,
            auto_project_id: None,
        };
    }
    if !is_personal_database_question(text) {
        return GroundingAnalysis {
            prompt: None,
            auto_project_id: None,
        };
    }
    let Some(index) = session.resume_index.as_ref() else {
        return GroundingAnalysis {
            prompt: None,
            auto_project_id: None,
        };
    };
    let Some(source_text) = session.resume_text.as_deref() else {
        return GroundingAnalysis {
            prompt: None,
            auto_project_id: None,
        };
    };

    let mentioned = index.find_mentioned_projects(text);
    let selected_is_mentioned = session
        .selected_project_id
        .as_deref()
        .map(|selected| mentioned.iter().any(|id| id == selected))
        .unwrap_or(false);
    if mentioned.len() > 1 && !selected_is_mentioned {
        let details: Vec<ProjectDetail> = mentioned
            .iter()
            .filter_map(|id| index.project_detail(id, source_text))
            .collect();
        return GroundingAnalysis {
            prompt: Some(GroundingPrompt {
                project_choices: projects_for_choice(&details),
                ..GroundingPrompt::empty(
                    GroundingPromptKind::ProjectChoice,
                    "This message mentions more than one project. Choose which project it refers to.",
                )
            }),
            auto_project_id: None,
        };
    }

    let mut auto_project_id: Option<String> = None;
    let detail = if selected_is_mentioned {
        session
            .selected_project_id
            .as_deref()
            .and_then(|selected| index.project_detail(selected, source_text))
    } else if let Some(mentioned_id) = mentioned.first() {
        let detail = index.project_detail(mentioned_id, source_text);
        if session.selected_project_id.as_deref() != Some(mentioned_id.as_str()) {
            auto_project_id = Some(mentioned_id.clone());
        }
        detail
    } else if let Some(selected_id) = session.selected_project_id.as_deref() {
        index.project_detail(selected_id, source_text)
    } else {
        let all = index.all_project_details(source_text);
        if all.len() == 1 {
            let only = &all[0];
            auto_project_id = Some(only.id.clone());
            Some(only.clone())
        } else if all.len() > 1 {
            return GroundingAnalysis {
                prompt: Some(GroundingPrompt {
                    project_choices: projects_for_choice(&all),
                    ..GroundingPrompt::empty(
                        GroundingPromptKind::ProjectChoice,
                        "This question needs documented project evidence. Choose which project this answer should use.",
                    )
                }),
                auto_project_id: None,
            };
        } else {
            None
        }
    };

    let Some(detail) = detail else {
        let suggestion = latest_suggestion_with_database(session);
        let note_question_id = suggestion
            .as_ref()
            .map(|(question_id, _, _)| question_id.clone())
            .or_else(|| session.questions.last().map(|question| question.id.clone()));
        return GroundingAnalysis {
            prompt: Some(GroundingPrompt {
                note_question_id,
                ..GroundingPrompt::empty(
                    GroundingPromptKind::AskDatabase,
                    "Which database did you use? Save an I said… note before attributing a database to you.",
                )
            }),
            auto_project_id: None,
        };
    };

    if let Some(conflict) = compute_conflict_for_detail(session, &detail) {
        if !conflict.acknowledged {
            return GroundingAnalysis {
                prompt: Some(GroundingPrompt {
                    conflict: Some(conflict.clone()),
                    project_id: Some(detail.id.clone()),
                    ..GroundingPrompt::empty(
                        GroundingPromptKind::Conflict,
                        "The résumé and your I said note disagree about this project fact. Resolve it before sending.",
                    )
                }),
                auto_project_id,
            };
        }
    }

    let note_terms = latest_database_note(session)
        .map(|(_, _, terms)| terms)
        .unwrap_or_default();
    if !note_terms.is_empty() {
        return GroundingAnalysis {
            prompt: None,
            auto_project_id,
        };
    }

    let project_dbs = effective_project_dbs(session, &detail);
    if project_dbs.is_empty() {
        if let Some((suggestion_question_id, _, _)) =
            latest_suggestion_with_database(session)
        {
            return GroundingAnalysis {
                prompt: Some(GroundingPrompt {
                    note_question_id: Some(suggestion_question_id),
                    project_id: Some(detail.id.clone()),
                    ..GroundingPrompt::empty(
                        GroundingPromptKind::AskDatabase,
                        "Which database did you use? Save an I said… note before attributing a database to you.",
                    )
                }),
                auto_project_id,
            };
        }
        if canonical_database_terms(text).is_empty() {
            let note_question_id = session
                .questions
                .last()
                .map(|question| question.id.clone());
            return GroundingAnalysis {
                prompt: Some(GroundingPrompt {
                    note_question_id,
                    project_id: Some(detail.id.clone()),
                    ..GroundingPrompt::empty(
                        GroundingPromptKind::AskDatabase,
                        "Which database did you use? Save an I said… note before attributing a database to you.",
                    )
                }),
                auto_project_id,
            };
        }
        return GroundingAnalysis {
            prompt: None,
            auto_project_id,
        };
    }
    if project_dbs.len() == 1 {
        return GroundingAnalysis {
            prompt: None,
            auto_project_id,
        };
    }
    let chosen = session.project_tech_choices.get(&detail.id);
    if let Some(choice) = chosen {
        if project_dbs
            .iter()
            .any(|term| term.eq_ignore_ascii_case(choice.as_str()))
        {
            return GroundingAnalysis {
                prompt: None,
                auto_project_id,
            };
        }
    }
    GroundingAnalysis {
        prompt: Some(GroundingPrompt {
            project_id: Some(detail.id.clone()),
            technology_choices: project_dbs,
            ..GroundingPrompt::empty(
                GroundingPromptKind::TechnologyChoice,
                "This project lists more than one database. Choose which one this answer should use.",
            )
        }),
        auto_project_id,
    }
}

#[derive(Clone, Debug)]
struct FencedCodeBlock {
    language: Option<String>,
    code: String,
    closed: bool,
}

fn extract_fenced_code_blocks(text: &str) -> Vec<FencedCodeBlock> {
    let mut blocks: Vec<FencedCodeBlock> = Vec::new();
    let mut current: Option<(Option<String>, Vec<String>)> = None;
    for raw_line in text.split_inclusive('\n') {
        let without_newline = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let line = without_newline.strip_suffix('\r').unwrap_or(without_newline);
        let trimmed_start = line.trim_start();
        if current.is_some() {
            if trimmed_start.starts_with("```") {
                if let Some((language, lines)) = current.take() {
                    blocks.push(FencedCodeBlock {
                        language,
                        code: lines.join("\n"),
                        closed: true,
                    });
                }
            } else if let Some((_, lines)) = current.as_mut() {
                lines.push(line.to_string());
            }
        } else if trimmed_start.starts_with("```") {
            let info = trimmed_start.trim_start_matches('`').trim();
            let language = info
                .split_whitespace()
                .next()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            current = Some((language, Vec::new()));
        }
    }
    if let Some((language, lines)) = current {
        blocks.push(FencedCodeBlock {
            language,
            code: lines.join("\n"),
            closed: false,
        });
    }
    blocks
}

fn text_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

fn split_problem_label(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    let colon = trimmed.find(':')?;
    let label = trimmed[..colon]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let rest = trimmed[colon + 1..].to_string();
    let matched = matches!(
        label.as_str(),
        "constraint"
            | "constraints"
            | "example"
            | "examples"
            | "signature"
            | "function signature"
            | "method signature"
            | "input limits"
            | "input limit"
            | "limits"
            | "limit"
            | "language"
            | "programming language"
            | "code language"
            | "correction"
            | "corrections"
            | "partial solution"
            | "partial code"
    ) || label
        .strip_prefix("example ")
        .map(|rest| rest.chars().all(|character| character.is_ascii_digit()))
        .unwrap_or(false);
    if matched {
        Some((label, rest))
    } else {
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProblemLabelKind {
    Constraints,
    Examples,
    Signature,
    InputLimits,
    Language,
    Corrections,
    PartialSolution,
}

fn problem_label_kind(label: &str) -> Option<ProblemLabelKind> {
    match label {
        "constraint" | "constraints" => Some(ProblemLabelKind::Constraints),
        "example" | "examples" => Some(ProblemLabelKind::Examples),
        "signature" | "function signature" | "method signature" => {
            Some(ProblemLabelKind::Signature)
        }
        "input limits" | "input limit" | "limits" | "limit" => {
            Some(ProblemLabelKind::InputLimits)
        }
        "language" | "programming language" | "code language" => {
            Some(ProblemLabelKind::Language)
        }
        "correction" | "corrections" => Some(ProblemLabelKind::Corrections),
        "partial solution" | "partial code" => Some(ProblemLabelKind::PartialSolution),
        _ => {
            if label
                .strip_prefix("example ")
                .map(|rest| !rest.is_empty() && rest.chars().all(|character| character.is_ascii_digit()))
                .unwrap_or(false)
            {
                Some(ProblemLabelKind::Examples)
            } else {
                None
            }
        }
    }
}

fn valid_language_label(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= 40
        && !trimmed.chars().any(|character| character.is_control())
}

fn normalize_language_tag(tag: &str) -> Option<String> {
    let lowered = tag.trim().to_lowercase();
    if lowered.is_empty() {
        return None;
    }
    let normalized = match lowered.as_str() {
        "py" | "python" | "python3" | "python 3" => "Python 3",
        "js" | "javascript" => "JavaScript",
        "ts" | "typescript" => "TypeScript",
        "java" => "Java",
        "c++" | "cpp" | "cxx" => "C++",
        "c#" | "csharp" | "cs" => "C#",
        "c" => "C",
        "go" | "golang" => "Go",
        "rs" | "rust" => "Rust",
        "kt" | "kotlin" => "Kotlin",
        "swift" => "Swift",
        "rb" | "ruby" => "Ruby",
        "php" => "PHP",
        "sql" => "SQL",
        _ => {
            if valid_language_label(tag) {
                return Some(tag.trim().to_string());
            }
            return None;
        }
    };
    Some(normalized.to_string())
}

#[derive(Default, Clone)]
struct ParsedProblemFields {
    constraints: Option<Vec<String>>,
    examples: Option<Vec<String>>,
    signature: Option<String>,
    input_limits: Option<Vec<String>>,
    language: Option<String>,
    corrections: Vec<String>,
    partial_solution: Option<String>,
}

fn parse_problem_fields(text: &str) -> ParsedProblemFields {
    let lines = text_lines(text);
    let mut parsed = ParsedProblemFields::default();
    let mut index = 0usize;
    while index < lines.len() {
        let Some((label, rest)) = split_problem_label(lines[index]) else {
            index += 1;
            continue;
        };
        let Some(kind) = problem_label_kind(&label) else {
            index += 1;
            continue;
        };
        if kind == ProblemLabelKind::Language {
            let mut value = rest.trim().to_string();
            index += 1;
            if value.is_empty() && index < lines.len() {
                value = lines[index].trim().to_string();
                index += 1;
            }
            if valid_language_label(&value) {
                parsed.language = Some(value);
            }
            continue;
        }
        let mut collected: Vec<String> = Vec::new();
        let inline = rest.trim_start();
        if matches!(
            kind,
            ProblemLabelKind::Signature | ProblemLabelKind::PartialSolution
        ) {
            if !inline.trim().is_empty() {
                collected.push(inline.trim_end().to_string());
            }
        } else if !inline.trim().is_empty() {
            collected.push(inline.trim().to_string());
        }
        index += 1;
        while index < lines.len() {
            let line = lines[index];
            if split_problem_label(line).is_some() {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if matches!(
                kind,
                ProblemLabelKind::Signature | ProblemLabelKind::PartialSolution
            ) {
                collected.push(line.trim_end().to_string());
            } else {
                collected.push(trimmed.to_string());
            }
            index += 1;
        }
        if collected.is_empty() {
            continue;
        }
        match kind {
            ProblemLabelKind::Constraints => parsed.constraints = Some(collected),
            ProblemLabelKind::Examples => parsed.examples = Some(collected),
            ProblemLabelKind::Signature => {
                let joined = collected.join("\n").trim().to_string();
                if !joined.is_empty() {
                    parsed.signature = Some(joined);
                }
            }
            ProblemLabelKind::InputLimits => parsed.input_limits = Some(collected),
            ProblemLabelKind::Corrections => parsed.corrections.extend(collected),
            ProblemLabelKind::PartialSolution => {
                let joined = collected.join("\n");
                if !joined.trim().is_empty() {
                    parsed.partial_solution = Some(joined);
                }
            }
            ProblemLabelKind::Language => {}
        }
    }
    parsed
}

fn detect_requested_language(text: &str) -> Option<String> {
    for line in text_lines(text) {
        if let Some((label, rest)) = split_problem_label(line) {
            if problem_label_kind(&label) == Some(ProblemLabelKind::Language) {
                let value = rest.trim();
                if valid_language_label(value) {
                    return Some(value.to_string());
                }
            }
        }
    }
    let lower = text.to_lowercase();
    static INTENT: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let intent = INTENT.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\b(?:use|using|in|with|write|implement|solve|translate|convert|code|language|prefer|answer|solution)\b[^.!?\n]{0,25})$",
        )
        .expect("language intent regex")
    });
    let mut best: Option<(usize, &'static str)> = None;
    for (canonical, variants) in LANGUAGE_ALIASES {
        for &variant in variants.iter() {
            let mut search_start = 0usize;
            while let Some(relative) = lower[search_start..].find(variant) {
                let start = search_start + relative;
                let end = start + variant.len();
                let before_ok = lower[..start]
                    .chars()
                    .next_back()
                    .map(|character| !token_char(character))
                    .unwrap_or(true);
                let after_ok = lower[end..]
                    .chars()
                    .next()
                    .map(|character| !token_char(character))
                    .unwrap_or(true);
                if before_ok && after_ok {
                    let window: String = lower[..start]
                        .chars()
                        .rev()
                        .take(40)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    if intent.is_match(window.as_str())
                        && best.map(|(best_start, _)| start >= best_start).unwrap_or(true)
                    {
                        best = Some((start, *canonical));
                    }
                }
                search_start = start + variant.len();
                if search_start >= lower.len() {
                    break;
                }
            }
        }
    }
    best.map(|(_, canonical)| canonical.to_string())
}

fn new_problem_record(topic_id: &str, question_id: &str, text: &str) -> ProblemRecord {
    let parsed = parse_problem_fields(text);
    let blocks = extract_fenced_code_blocks(text);
    let first_code = blocks.iter().find(|block| block.closed);
    let partial_code = first_code
        .map(|block| block.code.clone())
        .or(parsed.partial_solution.clone());
    let selected_language = parsed
        .language
        .clone()
        .or_else(|| detect_requested_language(text))
        .or_else(|| {
            first_code
                .and_then(|block| block.language.as_deref())
                .and_then(normalize_language_tag)
        });
    ProblemRecord {
        topic_id: topic_id.to_string(),
        version: 1,
        original_task: Some(LinkedText {
            record_id: question_id.to_string(),
            text: text.to_string(),
        }),
        constraints: parsed
            .constraints
            .unwrap_or_default()
            .into_iter()
            .map(|value| LinkedText {
                record_id: question_id.to_string(),
                text: value,
            })
            .collect(),
        selected_language,
        signature: parsed.signature.map(|value| LinkedText {
            record_id: question_id.to_string(),
            text: value,
        }),
        examples: parsed
            .examples
            .unwrap_or_default()
            .into_iter()
            .map(|value| LinkedText {
                record_id: question_id.to_string(),
                text: value,
            })
            .collect(),
        input_limits: parsed
            .input_limits
            .unwrap_or_default()
            .into_iter()
            .map(|value| LinkedText {
                record_id: question_id.to_string(),
                text: value,
            })
            .collect(),
        partial_solution: partial_code.map(|code| LinkedText {
            record_id: question_id.to_string(),
            text: code,
        }),
        last_completed_draft: None,
        confirmed_corrections: parsed
            .corrections
            .into_iter()
            .map(|value| LinkedText {
                record_id: question_id.to_string(),
                text: value,
            })
            .collect(),
    }
}

fn apply_problem_updates(
    existing: &ProblemRecord,
    question_id: &str,
    text: &str,
) -> (ProblemRecord, bool) {
    let mut problem = existing.clone();
    let parsed = parse_problem_fields(text);
    let blocks = extract_fenced_code_blocks(text);
    let first_code = blocks.iter().find(|block| block.closed);
    let mut changed = false;
    if let Some(constraints) = parsed.constraints {
        problem.constraints = constraints
            .into_iter()
            .map(|value| LinkedText {
                record_id: question_id.to_string(),
                text: value,
            })
            .collect();
        changed = true;
    }
    if let Some(examples) = parsed.examples {
        problem.examples = examples
            .into_iter()
            .map(|value| LinkedText {
                record_id: question_id.to_string(),
                text: value,
            })
            .collect();
        changed = true;
    }
    if let Some(signature) = parsed.signature {
        problem.signature = Some(LinkedText {
            record_id: question_id.to_string(),
            text: signature,
        });
        changed = true;
    }
    if let Some(input_limits) = parsed.input_limits {
        problem.input_limits = input_limits
            .into_iter()
            .map(|value| LinkedText {
                record_id: question_id.to_string(),
                text: value,
            })
            .collect();
        changed = true;
    }
    if let Some(language) = parsed
        .language
        .clone()
        .or_else(|| detect_requested_language(text))
    {
        if problem.selected_language.as_deref() != Some(language.as_str()) {
            problem.selected_language = Some(language);
            changed = true;
        }
    }
    if let Some(code) = first_code
        .map(|block| block.code.clone())
        .or(parsed.partial_solution)
    {
        problem.partial_solution = Some(LinkedText {
            record_id: question_id.to_string(),
            text: code,
        });
        changed = true;
        if let Some(tag) = first_code.and_then(|block| block.language.as_deref()) {
            if let Some(language) = normalize_language_tag(tag) {
                if problem.selected_language.as_deref() != Some(language.as_str()) {
                    problem.selected_language = Some(language);
                }
            }
        }
    }
    if !parsed.corrections.is_empty() {
        for correction in parsed.corrections {
            problem.confirmed_corrections.push(LinkedText {
                record_id: question_id.to_string(),
                text: correction,
            });
        }
        changed = true;
    }
    if changed {
        problem.version = problem.version.saturating_add(1);
    }
    (problem, changed)
}

fn back_to_first_topic_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:back to|return to|go back to|switch to)\s+(?:the\s+)?(?:first|original)\s+(?:problem|question|task)\b|\bback to\s+(?:the\s+)?first\b",
        )
        .expect("back to first regex")
    })
}

fn new_problem_phrase_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:new problem|another problem|different problem|next problem|new question|new task)\b")
            .expect("new problem phrase regex")
    })
}

fn strong_follow_opening_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)^\s*(?:what if|what about|how about|can you|could you|why\b|explain\b|optimize\b|optimi[sz]e\b|follow[- ]?up\b|hint\b|approach\b|dry run\b|debug\b|fix\b|translate\b|convert\b|rewrite\b|refactor\b|complexity\b)")
            .expect("strong follow opening regex")
    })
}

fn follow_up_cue_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:this|that|it|its|above|previous|earlier|same problem|same code|same solution|the code|the solution|the answer|the approach|the algorithm|the problem|the task|what if|follow[- ]?up|optimize|optimi[sz]e|complexity|dry run|brute force|alternative|another approach|faster|slower|edge case|why does|translate|convert to|rewrite|refactor|hint|approach only|no code)\b")
            .expect("follow up cue regex")
    })
}

fn deictic_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)\b(?:this|that|it|its|above|previous|earlier|same problem|same code|the code|the solution|the answer|the approach|the algorithm|the problem|the task)\b")
            .expect("deictic regex")
    })
}

fn new_problem_cue_regex() -> &'static Regex {
    static REGEX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(r"(?i)(?:^\s*(?:given|write|implement|solve|find|return|design|create|build|determine|compute|count|merge|sort|search|reverse|remove|insert|delete|validate|check|parse|generate|calculate)\b|\b(?:input|output|constraints?|examples?)\s*(?:\d+)?\s*:|\bgiven\s+(?:an?|the|two|three|a list|an array)\b|\breturn\s+(?:the|an?|true|false|all|any|its)\b)")
            .expect("new problem cue regex")
    })
}

fn classify_topic(
    session: &Session,
    text: &str,
    reply_target: Option<&ReplyTargetInput>,
) -> Result<TopicDecision, String> {
    if let Some(target) = reply_target {
        if target.new_topic && target.topic_id.is_some() {
            return Err("Choose either a new topic or an existing topic, not both.".to_string());
        }
        if target.new_topic {
            return Ok(TopicDecision::New);
        }
        if let Some(topic_id) = &target.topic_id {
            if !session.topics.contains_key(topic_id) {
                return Err("That problem is no longer in this session.".to_string());
            }
            return Ok(TopicDecision::Topic(topic_id.clone()));
        }
    }
    let coding_type = matches!(
        session.interview_type,
        InterviewType::Coding | InterviewType::Technical
    );
    if !coding_type {
        return Ok(TopicDecision::New);
    }
    let Some(active_topic) = session.active_topic_id.as_ref() else {
        return Ok(TopicDecision::New);
    };
    if back_to_first_topic_regex().is_match(text) {
        if let Some(first) = session.topic_order.first() {
            return Ok(TopicDecision::Topic(first.clone()));
        }
        return Ok(TopicDecision::New);
    }
    if new_problem_phrase_regex().is_match(text) {
        return Ok(TopicDecision::New);
    }
    if strong_follow_opening_regex().is_match(text) {
        return Ok(TopicDecision::Topic(active_topic.clone()));
    }
    let has_deictic = deictic_regex().is_match(text);
    let has_new_cue = new_problem_cue_regex().is_match(text);
    let has_follow_cue = follow_up_cue_regex().is_match(text);
    if has_deictic && !has_new_cue {
        return Ok(TopicDecision::Topic(active_topic.clone()));
    }
    if has_new_cue && has_deictic {
        return Ok(TopicDecision::Ambiguous);
    }
    if has_new_cue && has_follow_cue {
        return Ok(TopicDecision::Ambiguous);
    }
    if has_new_cue {
        return Ok(TopicDecision::New);
    }
    let _ = has_follow_cue;
    Ok(TopicDecision::Topic(active_topic.clone()))
}

enum TopicDecision {
    New,
    Topic(String),
    Ambiguous,
    Explicit { topic_id: String, reply_ids: Vec<String> },
}

fn validate_reply_to_ids(
    session: &Session,
    new_question_id: &str,
    reply_to_ids: &[String],
) -> Result<(), String> {
    if reply_to_ids.is_empty() {
        return Ok(());
    }
    let existing: HashMap<&str, &QuestionRecord> = session
        .questions
        .iter()
        .map(|question| (question.id.as_str(), question))
        .collect();
    let mut seen: HashSet<&str> = HashSet::new();
    for id in reply_to_ids {
        if id == new_question_id {
            return Err("A question cannot reply to itself.".to_string());
        }
        if !seen.insert(id.as_str()) {
            return Err("reply_to_ids contains a duplicate question reference.".to_string());
        }
        if !existing.contains_key(id.as_str()) {
            return Err("A linked question is missing from this session.".to_string());
        }
    }
    // References only point to earlier questions. Confirm the new link does not
    // create a cycle if the graph is later extended in another order.
    for id in reply_to_ids {
        let mut stack = vec![id.as_str()];
        let mut visited: HashSet<&str> = HashSet::new();
        while let Some(current) = stack.pop() {
            if current == new_question_id {
                return Err("Question references would create a cycle.".to_string());
            }
            if !visited.insert(current) {
                continue;
            }
            if let Some(question) = existing.get(current) {
                for parent in &question.reply_to_ids {
                    stack.push(parent.as_str());
                }
            }
        }
    }
    Ok(())
}

fn last_question_id_for_topic(session: &Session, topic_id: &str) -> Option<String> {
    session
        .questions
        .iter()
        .rev()
        .find(|question| question.topic_id == topic_id)
        .map(|question| question.id.clone())
}

fn validate_note_text(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Enter a short note.".to_string());
    }
    if trimmed
        .chars()
        .any(|character| character.is_control())
        || trimmed.contains('\n')
        || trimmed.contains('\r')
    {
        return Err("Keep the note on one line.".to_string());
    }
    if trimmed.len() > MAX_NOTE_BYTES {
        return Err("Keep the note shorter than 1,000 bytes.".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_correction_text(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Enter the corrected project fact.".to_string());
    }
    if trimmed.chars().any(|character| character.is_control()) {
        return Err("Keep the corrected fact on one line.".to_string());
    }
    if trimmed.len() > MAX_CORRECTION_BYTES {
        return Err("Keep the corrected fact shorter than 1,000 bytes.".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_question_text(text: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("Type a question before sending.".to_string());
    }
    if text.len() > MAX_QUESTION_BYTES {
        return Err("The message is larger than the 32 KB input limit. Shorten it before sending.".to_string());
    }
    if text
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err("The message contains unsupported control characters.".to_string());
    }
    Ok(text.to_string())
}

fn context_error_message(error: ContextError) -> String {
    match error {
        ContextError::UnknownLimit { estimated_tokens } => format!(
            "The selected model does not report a context limit, so the request cannot be verified to fit (estimated {estimated_tokens} input tokens). Shorten the input or choose another model before sending."
        ),
        ContextError::TooLarge {
            estimated_tokens,
            available_tokens,
            response_reserve,
            safety_margin,
        } => format!(
            "The answer request is estimated at {estimated_tokens} input tokens, which exceeds the {available_tokens} tokens available after reserving {response_reserve} output tokens and a {safety_margin}-token safety margin. Shorten the input or choose another model before sending."
        ),
    }
}

fn linked_snippet_from_ref(
    session: &Session,
    reference: &LinkedCodeRef,
) -> Result<LinkedCodeSnippet, String> {
    let question = session
        .questions
        .iter()
        .find(|question| question.id == reference.question_id)
        .ok_or_else(|| "The selected code revision is missing. Paste or select the code again.".to_string())?;
    let attempt = question
        .attempts
        .iter()
        .find(|attempt| attempt.id == reference.attempt_id)
        .ok_or_else(|| "The selected code revision is missing. Paste or select the code again.".to_string())?;
    if attempt.origin != AttemptOrigin::Provider || attempt.status != AttemptStatus::Completed {
        return Err("Use this code requires a completed suggestion.".to_string());
    }
    let blocks = extract_fenced_code_blocks(attempt.text.as_str());
    let block = blocks
        .get(reference.block_index)
        .filter(|block| block.closed)
        .ok_or_else(|| "The selected code revision is missing or ambiguous. Paste or select the code again.".to_string())?;
    if block.code.len() > MAX_ANSWER_BYTES {
        return Err("That code snippet is too large for the in-memory draft limit.".to_string());
    }
    Ok(LinkedCodeSnippet {
        source_question_id: question.id.clone(),
        source_attempt_id: attempt.id.clone(),
        block_index: reference.block_index,
        language: block.language.clone(),
        code: block.code.clone(),
    })
}

fn add_record(
    session: &mut Session,
    source: RecordSource,
    text: String,
    linked_question_id: Option<String>,
    linked_record_id: Option<String>,
) -> String {
    let next = session.next_record_seq.wrapping_add(1).max(1);
    session.next_record_seq = next;
    let record_id = format!("R{next}");
    session.records.push(Record {
        record_id: record_id.clone(),
        session_id: session.id,
        sequence: next,
        source,
        text,
        revision: 1,
        state: RecordState::Committed,
        linked_question_id,
        linked_record_id,
    });
    record_id
}

fn update_note_record(
    session: &mut Session,
    record_id: &str,
    text: String,
    linked_question_id: &str,
) -> u64 {
    if let Some(record) = session
        .records
        .iter_mut()
        .find(|record| record.record_id == record_id)
    {
        record.text = text;
        record.revision = record.revision.saturating_add(1);
        record.state = RecordState::Committed;
        record.source = RecordSource::ISaidNote;
        record.linked_question_id = Some(linked_question_id.to_string());
        record.revision
    } else {
        let record_id = add_record(
            session,
            RecordSource::ISaidNote,
            text,
            Some(linked_question_id.to_string()),
            None,
        );
        let _ = record_id;
        1
    }
}
pub fn start_session(state: &AppState) -> Result<SessionSnapshot, String> {
    {
        let store = lock_store(state);
        if store.active.is_some() {
            return Err("A session is already active.".to_string());
        }
    }

    struct SetupCopy {
        setup_generation: u64,
        profile_key: String,
        display_name: String,
        provider: AnswerProvider,
        model: ModelInfo,
        credential_revision: u64,
        interview_type: InterviewType,
        context_scope: ContextScope,
        transcription_language: TranscriptionLanguageConfig,
        detector: DetectorSettings,
        resume_text: String,
        jd_text: String,
        resume_summary: String,
        jd_summary: String,
        resume_index: crate::interview::ResumeIndex,
        selected_project_id: Option<String>,
        manual_chat: bool,
        deepgram_saved: bool,
        gemini_saved: bool,
        gemini_credential_revision: u64,
    }

    let copy = {
        let setup = lock_setup(state);
        let profile = setup
            .profile
            .as_ref()
            .ok_or_else(|| "Select a profile first.".to_string())?;
        let provider = setup
            .selected_provider
            .ok_or_else(|| "Choose an answer provider before starting.".to_string())?;
        let model = setup
            .selected_model
            .clone()
            .ok_or_else(|| "Choose a model before starting a session.".to_string())?;
        if model.provider == AnswerProvider::Gemini
            && model.id.eq_ignore_ascii_case(crate::catalog::REDIRECTED_FLASH)
        {
            return Err(crate::catalog::FLASH_MIGRATION.to_string());
        }
        let resume = setup
            .interview
            .resume
            .as_ref()
            .ok_or_else(|| "Review the résumé and job description before starting.".to_string())?;
        let jd = setup
            .interview
            .job_description
            .as_ref()
            .ok_or_else(|| "Review the résumé and job description before starting.".to_string())?;
        let resume_text = resume.document.text.clone();
        let selected_project_id = setup
            .interview
            .selected_project_id
            .clone()
            .filter(|id| resume.index.project_detail(id, &resume_text).is_some());
        SetupCopy {
            setup_generation: setup.setup_generation,
            profile_key: profile.profile_key.clone(),
            display_name: profile.display_name.clone(),
            provider,
            model,
            credential_revision: setup.credential_revisions.for_provider(provider),
            interview_type: setup.interview.interview_type,
            context_scope: setup.interview.context_scope,
            transcription_language: setup.interview.transcription_language.clone(),
            detector: setup.interview.detector.clone(),
            resume_text,
            jd_text: jd.text.clone(),
            resume_summary: resume.document.summary_text.clone(),
            jd_summary: jd.summary_text.clone(),
            resume_index: resume.index.clone(),
            selected_project_id,
            manual_chat: setup.manual_chat,
            deepgram_saved: setup.keys.deepgram,
            gemini_saved: setup.keys.gemini,
            gemini_credential_revision: setup.credential_revisions.gemini,
        }
    };

    let spoken_language = copy.transcription_language.display_label();
    let glossary = Glossary::build(
        copy.resume_text.as_str(),
        copy.jd_text.as_str(),
        Some(&copy.resume_index),
    );
    let deepgram_configured = copy.deepgram_saved && !copy.manual_chat;

    let mut store = lock_store(state);
    if store.active.is_some() {
        return Err("A session is already active.".to_string());
    }
    let next_session_id = store.next_session_id.wrapping_add(1).max(1);
    store.next_session_id = next_session_id;
    let mut session = Session {
        id: next_session_id,
        setup_generation: copy.setup_generation,
        profile_key: copy.profile_key,
        profile_display_name: copy.display_name,
        provider: copy.provider,
        model: copy.model,
        credential_revision: copy.credential_revision,
        interview_type: copy.interview_type,
        context_scope: copy.context_scope,
        transcription_language: copy.transcription_language,
        detector: copy.detector.clone(),
        gemini_key_configured: copy.gemini_saved,
        gemini_credential_revision: copy.gemini_credential_revision,
        spoken_language,
        glossary,
        listening: ListeningState::new(
            deepgram_configured,
            copy.manual_chat,
            copy.gemini_saved,
            copy.detector,
        ),
        resume_text: Some(copy.resume_text),
        jd_text: Some(copy.jd_text),
        resume_summary: Some(copy.resume_summary),
        jd_summary: Some(copy.jd_summary),
        resume_index: Some(copy.resume_index),
        selected_project_id: copy.selected_project_id,
        project_tech_choices: HashMap::new(),
        corrections: Vec::new(),
        active_topic_id: None,
        topics: HashMap::new(),
        topic_order: Vec::new(),
        questions: Vec::new(),
        records: Vec::new(),
        code_language_preference: None,
        response_override: ResponseMode::Auto,
        prefer_low_latency: copy.provider == AnswerProvider::OpenRouter,
        gemini_thinking: GeminiThinkingSetting::ProviderDefault,
        active_answer: None,
        revision: 0,
        context_revision: 0,
        manual_context_epoch: 0,
        claimed_submissions: HashSet::new(),
        next_question_seq: 0,
        next_attempt_seq: 0,
        next_topic_seq: 0,
        next_record_seq: 0,
        next_operation_id: 0,
        next_correction_seq: 0,
        started_at: Instant::now(),
        cache: ContextCache::default(),
        transports: HashMap::new(),
        grounding_conflict_ack: None,
        transcript_queue_paused: false,
        automation_held: false,
        metrics: MetricsState::default(),
        screenshot: None,
        screenshot_revision: 0,
        screenshot_capture_open: false,
        screenshot_capture_cancel: None,
    };
    context::rebuild_stable_cache(&mut session);
    context::refresh_cache(&mut session);
    let snapshot = snapshot_of(&session);
    store.active = Some(session);
    Ok(snapshot)
}

pub fn end_session(state: &AppState, session_id: Option<u64>) -> Result<(), String> {
    let taken = {
        let mut store = lock_store(state);
        if let Some(expected_id) = session_id {
            if let Some(active) = store.active.as_ref() {
                if active.id != expected_id {
                    return Err(
                        "The session changed before it could be ended.".to_string(),
                    );
                }
            }
        }
        store.active.take()
    };
    if let Some(mut session) = taken {
        if let Some(token) = session.screenshot_capture_cancel.take() {
            token.store(true, AtomicOrdering::SeqCst);
        }
        session.screenshot = None;
        listening::shutdown_runtime(session.listening.runtime.take());
        if let Some(active) = &session.active_answer {
            let _ = active.cancel_tx.send(true);
        }
        drop(session);
    }
    setup::clear_after_session_end(state);
    Ok(())
}

pub fn cleanup_all(state: &AppState) {
    let _ = end_session(state, None);
}

pub fn has_active_session(state: &AppState) -> bool {
    lock_store(state).active.is_some()
}

pub fn get_session_snapshot(state: &AppState) -> Option<SessionSnapshot> {
    let store = lock_store(state);
    store.active.as_ref().map(snapshot_of)
}

pub fn get_review_documents(
    state: &AppState,
    session_id: u64,
) -> Result<SessionReviewDocuments, String> {
    let store = lock_store(state);
    let session = store
        .active
        .as_ref()
        .ok_or_else(|| "No active session.".to_string())?;
    if session.id != session_id {
        return Err("The session changed before the documents could be read.".to_string());
    }
    if session.context_scope != ContextScope::ProblemOnly {
        return Err("The session already uses Interview context.".to_string());
    }
    let make_text = |text: &Option<String>, label: &str| -> Result<String, String> {
        text.clone()
            .ok_or_else(|| format!("The reviewed {label} is not available in this session."))
    };
    Ok(SessionReviewDocuments {
        resume_text: make_text(&session.resume_text, "résumé")?,
        job_description_text: make_text(&session.jd_text, "job description")?,
    })
}

fn cancel_screenshot_worker(session: &mut Session) {
    if let Some(token) = session.screenshot_capture_cancel.take() {
        token.store(true, AtomicOrdering::SeqCst);
    }
}

fn next_screenshot_revision(session: &mut Session) -> u64 {
    let next = session.screenshot_revision.wrapping_add(1).max(1);
    session.screenshot_revision = next;
    next
}

fn sanitize_source_name(source_name: &str, kind: ScreenSourceKind) -> String {
    let cleaned: String = source_name
        .chars()
        .filter(|character| !character.is_control())
        .take(120)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        match kind {
            ScreenSourceKind::Display => "Selected display".to_string(),
            ScreenSourceKind::Window => "Selected window".to_string(),
        }
    } else {
        trimmed.to_string()
    }
}

pub fn begin_screenshot(
    state: &AppState,
    session_id: u64,
    base_revision: u64,
) -> Result<ScreenshotBeginResponse, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    cancel_screenshot_worker(session);
    session.screenshot = None;
    let revision = next_screenshot_revision(session);
    session.screenshot_capture_open = true;
    session.screenshot_capture_cancel = Some(Arc::new(AtomicBool::new(false)));
    automation::invalidate_pending(
        session,
        "Screenshot capture started; pending automatic work was invalidated. Fresh speech is required.",
    );
    bump_revision(session);
    let snapshot = snapshot_of(session);
    Ok(ScreenshotBeginResponse { revision, snapshot })
}

pub fn cancel_screenshot(
    state: &AppState,
    session_id: u64,
    revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let Some(session) = store.active.as_mut() else {
        return Err("No active session.".to_string());
    };
    if session.id != session_id {
        return Err("The session changed before the screenshot could be cancelled.".to_string());
    }
    if session.screenshot_revision == revision {
        cancel_screenshot_worker(session);
        session.screenshot = None;
        session.screenshot_capture_open = false;
        let _ = next_screenshot_revision(session);
        bump_revision(session);
    }
    Ok(snapshot_of(session))
}

pub fn remove_screenshot(
    state: &AppState,
    session_id: u64,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    cancel_screenshot_worker(session);
    let had_image = session.screenshot.take().is_some();
    session.screenshot_capture_open = false;
    if had_image {
        let _ = next_screenshot_revision(session);
    }
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn set_session_paused(state: &AppState, session_id: u64, paused: bool) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let Some(session) = store.active.as_mut() else {
        return Err("No active session.".to_string());
    };
    if session.id != session_id {
        return Err("The session changed before the screenshot could be cleared.".to_string());
    }
    session.transcript_queue_paused = paused;
    if !paused {
        return Ok(snapshot_of(session));
    }
    if let Some(active) = &session.active_answer {
        let _ = active.cancel_tx.send(true);
    }
    let had_media = session.screenshot.is_some()
        || session.screenshot_capture_open
        || session.screenshot_capture_cancel.is_some();
    cancel_screenshot_worker(session);
    session.screenshot = None;
    session.screenshot_capture_open = false;
    if had_media {
        let _ = next_screenshot_revision(session);
        bump_revision(session);
    }
    Ok(snapshot_of(session))
}

pub fn screenshot_preview_data_url(
    state: &AppState,
    session_id: u64,
    revision: u64,
) -> Option<String> {
    let store = lock_store(state);
    let session = store
        .active
        .as_ref()
        .filter(|session| session.id == session_id)?;
    let pending = session
        .screenshot
        .as_ref()
        .filter(|pending| pending.revision == revision)?;
    Some(format!(
        "data:{};base64,{}",
        pending.mime_type,
        answer::base64_encode(pending.bytes.as_slice())
    ))
}

fn reset_failed_capture(state: &AppState, session_id: u64, revision: u64) {
    let mut store = lock_store(state);
    let Some(session) = store.active.as_mut() else {
        return;
    };
    if session.id != session_id || session.screenshot_revision != revision {
        return;
    }
    session.screenshot_capture_open = false;
    if let Some(token) = session.screenshot_capture_cancel.take() {
        token.store(true, AtomicOrdering::SeqCst);
    }
}

pub async fn capture_screenshot(
    app: &AppHandle,
    session_id: u64,
    revision: u64,
    source_id: String,
    source_name: String,
) -> Result<ScreenshotCaptureResponse, String> {
    let (cancel_token, profile_key, setup_generation) = {
        let state = app.state::<AppState>();
        let store = lock_store(state.inner());
        let Some(session) = store
            .active
            .as_ref()
            .filter(|session| session.id == session_id)
        else {
            return Err("No active session.".to_string());
        };
        if session.screenshot_revision != revision || !session.screenshot_capture_open {
            return Err(
                "The screenshot capture was superseded or the preview was closed.".to_string(),
            );
        }
        let token = session
            .screenshot_capture_cancel
            .clone()
            .ok_or_else(|| "The screenshot capture was superseded.".to_string())?;
        if token.load(AtomicOrdering::SeqCst) {
            return Err("The screenshot capture was superseded.".to_string());
        }
        (token, session.profile_key.clone(), session.setup_generation)
    };
    let token_for_worker = cancel_token.clone();
    let source_id_for_worker = source_id.clone();
    let capture_result = tauri::async_runtime::spawn_blocking(
        move || -> Result<screenshot::EncodedImage, screenshot::ScreenCaptureError> {
            if token_for_worker.load(AtomicOrdering::SeqCst) {
                return Err(screenshot::ScreenCaptureError::new(
                    ScreenCaptureErrorKind::Cancelled,
                    "The screenshot capture was superseded.",
                ));
            }
            let frame = screenshot::capture_source(source_id_for_worker.as_str())?;
            if token_for_worker.load(AtomicOrdering::SeqCst) {
                return Err(screenshot::ScreenCaptureError::new(
                    ScreenCaptureErrorKind::Cancelled,
                    "The screenshot capture was superseded.",
                ));
            }
            screenshot::encode_frame(frame, Some(token_for_worker.as_ref()))
        },
    )
    .await;
    let encoded = match capture_result {
        Ok(Ok(encoded)) => encoded,
        Ok(Err(error)) => {
            let state = app.state::<AppState>();
            reset_failed_capture(state.inner(), session_id, revision);
            return Err(error.message);
        }
        Err(_) => {
            let state = app.state::<AppState>();
            reset_failed_capture(state.inner(), session_id, revision);
            return Err("The screenshot capture failed.".to_string());
        }
    };
    let preview_data_url = format!(
        "data:{};base64,{}",
        encoded.mime_type,
        answer::base64_encode(encoded.bytes.as_slice())
    );
    let state = app.state::<AppState>();
    let mut store = lock_store(state.inner());
    let Some(session) = store.active.as_mut() else {
        return Err("The session ended before the screenshot was ready.".to_string());
    };
    if session.id != session_id {
        return Err("The session ended before the screenshot was ready.".to_string());
    }
    if session.setup_generation != setup_generation || session.profile_key != profile_key {
        return Err(
            "The profile changed before the screenshot was ready. Nothing was kept.".to_string(),
        );
    }
    if cancel_token.load(AtomicOrdering::SeqCst)
        || session.screenshot_revision != revision
        || !session.screenshot_capture_open
    {
        return Err(
            "The screenshot capture was superseded or the preview was closed.".to_string(),
        );
    }
    let source_kind = if source_id.starts_with("display:") {
        ScreenSourceKind::Display
    } else {
        ScreenSourceKind::Window
    };
    let clean_name = sanitize_source_name(source_name.as_str(), source_kind);
    session.screenshot = Some(PendingScreenshot {
        revision,
        source_id,
        source_name: clean_name,
        source_kind,
        mime_type: encoded.mime_type,
        width: encoded.width,
        height: encoded.height,
        bytes: encoded.bytes,
        preparation_ms: encoded.preparation_ms,
    });
    session.screenshot_capture_open = false;
    session.screenshot_capture_cancel = None;
    bump_revision(session);
    let snapshot = snapshot_of(session);
    Ok(ScreenshotCaptureResponse {
        revision,
        snapshot,
        preview_data_url,
    })
}

pub async fn capture_top_screenshot_auto(
    app: &AppHandle,
    session_id: u64,
    revision: u64,
) -> Result<ScreenshotCaptureResponse, String> {
    let selected = tauri::async_runtime::spawn_blocking(screenshot::top_window_source).await;
    let (source_id, source_name) = match selected {
        Ok(Ok(source)) => source,
        Ok(Err(error)) => {
            let state = app.state::<AppState>();
            reset_failed_capture(state.inner(), session_id, revision);
            return Err(error.message);
        }
        Err(_) => {
            let state = app.state::<AppState>();
            reset_failed_capture(state.inner(), session_id, revision);
            return Err("The screenshot capture failed.".to_string());
        }
    };
    capture_screenshot(app, session_id, revision, source_id, source_name).await
}

pub fn sync_session_clock(state: &AppState, session_id: u64) -> Result<SessionClockSync, String> {
    let store = lock_store(state);
    let session = store
        .active
        .as_ref()
        .filter(|session| session.id == session_id)
        .ok_or_else(|| "No active session.".to_string())?;
    Ok(SessionClockSync {
        session_ms: metrics::session_now_ms(session),
    })
}

pub fn acknowledge_ui_render(
    state: &AppState,
    session_id: u64,
    attempt_id: String,
    operation_id: u64,
    mapped_session_ms: u64,
    uncertainty_ms: u64,
) -> Result<(), String> {
    let mut store = lock_store(state);
    let Some(session) = store.active.as_mut() else {
        return Ok(());
    };
    if session.id != session_id {
        return Ok(());
    }
    let _ = metrics::record_ui_render_ack(
        session,
        attempt_id.as_str(),
        operation_id,
        mapped_session_ms.min(u32::MAX as u64 * 1000),
        uncertainty_ms.min(5_000),
    );
    Ok(())
}

pub fn set_question_missed(
    state: &AppState,
    session_id: u64,
    question_id: String,
    missed: bool,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let Some(question) = session
        .questions
        .iter_mut()
        .find(|question| question.id == question_id)
    else {
        return Err("That question is not in this session.".to_string());
    };
    let changed = question.missed_by_user != missed;
    if changed {
        question.missed_by_user = missed;
    }
    if changed {
        bump_revision(session);
    }
    Ok(snapshot_of(session))
}

fn restore_selection(session: &mut Session, previous: Option<String>) {
    session.selected_project_id = previous;
}

#[derive(Clone, Debug, Default)]
pub struct SendOptions {
    pub reply_to_ids: Option<Vec<String>>,
    pub record_as_speech: bool,
    pub replace_current: bool,
    pub submission_id: Option<String>,
}

pub(crate) fn retire_active_attempt(session: &mut Session, message: &str) {
    let Some(active) = session.active_answer.take() else {
        return;
    };
    let _ = active.cancel_tx.send(true);
    let mut was_active = false;
    if let Some(attempt) = find_attempt_mut(session, &active.question_id, &active.attempt_id) {
        if attempt.status.is_active() {
            was_active = true;
            attempt.status = AttemptStatus::Stopped;
            attempt.error_code = Some(AnswerErrorCode::Stopped);
            attempt.message = Some(message.to_string());
            attempt.context_changed = true;
        }
    }
    if was_active {
        session.metrics.reliability.early_cancellations = session
            .metrics
            .reliability
            .early_cancellations
            .saturating_add(1);
    }
    clear_problem_draft_reference(session, &active.question_id, &active.attempt_id);
}

pub(crate) fn prepare_dispatch_locked(
    session: &mut Session,
    session_id: u64,
    input: DispatchInput,
    sink: AnswerSink,
) -> Result<PreparedQuestion, String> {
    prepare_message_locked(session, session_id, input, sink, false)
}

pub(crate) fn prepare_message_locked(
    session: &mut Session,
    session_id: u64,
    input: DispatchInput,
    sink: AnswerSink,
    replace_current: bool,
) -> Result<PreparedQuestion, String> {
    let DispatchInput {
        text,
        speech_draft_id,
        record_as_speech,
        reply_target,
        forced_reply_to_ids,
        forced_new_topic,
        linked_code,
        allow_personal_in_problem_only,
        automatic,
        base_revision: _,
        submission_id,
        timing,
        screenshot_revision,
    } = input;
    let mut timing = timing;
    let text = match speech_draft_id.as_deref() {
        Some(draft_id) => {
            let draft_text = listening::draft_text(session, draft_id)
                .ok_or_else(|| "That speech draft is no longer available.".to_string())?;
            let draft_timing = listening::draft_timing(session, draft_id);
            if timing.finalized_transcript_ms.is_none() {
                timing.finalized_transcript_ms = draft_timing.finalized_ms;
            }
            if timing.last_word_end_ms.is_none() {
                timing.last_word_end_ms = draft_timing.last_word_end_ms;
            }
            validate_question_text(&draft_text)?
        }
        None => validate_question_text(&text)?,
    };
    if speech_draft_id.is_some() && screenshot_revision.is_some() {
        return Err(
            "Screenshots cannot be attached to a speech draft. Combine the speech into the typed question instead."
                .to_string(),
        );
    }
    let screenshot_meta = match screenshot_revision {
        Some(revision) => {
            let Some(pending) = session
                .screenshot
                .as_ref()
                .filter(|pending| pending.revision == revision)
            else {
                return Err(
                    "The screenshot changed or is no longer available. Review the preview before sending."
                        .to_string(),
                );
            };
            if session.model.vision == VisionCapability::Unsupported {
                return Err(
                    "The selected model does not support image input. Choose another compatible model or remove the screenshot before sending."
                        .to_string(),
                );
            }
            if !matches!(pending.mime_type.as_str(), "image/png" | "image/jpeg")
                || pending.bytes.is_empty()
                || pending.bytes.len() > screenshot::MAX_IMAGE_BYTES
            {
                return Err(
                    "The screenshot preview is not a valid bounded PNG or JPEG. Remove it and retake the screenshot."
                        .to_string(),
                );
            }
            Some((
                pending.revision,
                pending.width,
                pending.height,
                pending.mime_type.clone(),
            ))
        }
        None => None,
    };
    let has_screenshot = screenshot_meta.is_some();
    let image_estimated_tokens = screenshot_meta
        .as_ref()
        .map(|(_, width, height, _)| screenshot::estimated_image_tokens(*width, *height));
    if let Some(submission) = submission_id.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        if session.claimed_submissions.contains(submission) {
            session.metrics.reliability.duplicate_attempts_suppressed = session
                .metrics
                .reliability
                .duplicate_attempts_suppressed
                .saturating_add(1);
            return Err("This request was already sent.".to_string());
        }
    }
    if !replace_current && session.active_answer.is_some() {
        return Err("Abort the current answer before sending another question.".to_string());
    }
    let approved_at = metrics::session_now_ms(session);
    let memory_before = compute_memory_usage(session);
    if memory_before.exceeded
        || memory_before
            .used_bytes
            .saturating_add(text.len())
            .saturating_add(1024)
            > SESSION_MEMORY_LIMIT_BYTES
    {
        return Ok(PreparedQuestion {
            outcome: SendQuestionOutcome::memory_limit(
                "The session reached its in-memory limit. Existing text is preserved; End Session releases it."
                    .to_string(),
            ),
            snapshot: None,
            task: None,
        });
    }

    let previous_has_no_note = session
        .questions
        .last()
        .map(|question| question.note.is_none())
        .unwrap_or(true);
    let local_spoken_unknown =
        !automatic && is_what_did_you_say_question(&text) && previous_has_no_note;
    if local_spoken_unknown && has_screenshot {
        return Err(
            "This message is answered locally without using the screenshot. Remove the screenshot or ask a provider question."
                .to_string(),
        );
    }

    if !automatic && !local_spoken_unknown
        && session.context_scope == ContextScope::ProblemOnly
        && looks_personal_question(&text)
        && !allow_personal_in_problem_only
    {
        let prompt = GroundingPrompt::empty(
            GroundingPromptKind::ScopeChoice,
            "This looks like a personal question. Problem only omits the reviewed résumé and job description. Switch scope with a review, or stay in Problem only for this message.",
        );
        return Ok(PreparedQuestion {
            outcome: SendQuestionOutcome::prompt(SendStatus::NeedsScopeChoice, prompt),
            snapshot: None,
            task: None,
        });
    }

    let decision = if forced_new_topic {
        TopicDecision::New
    } else if let Some(ids) = forced_reply_to_ids
        .as_ref()
        .filter(|ids| !ids.is_empty())
    {
        let mut latest: Option<&QuestionRecord> = None;
        for id in ids {
            let Some(question) = session
                .questions
                .iter()
                .find(|question| &question.id == id)
            else {
                return Err("A linked question is missing from this session.".to_string());
            };
            if latest
                .map(|current| current.sequence < question.sequence)
                .unwrap_or(true)
            {
                latest = Some(question);
            }
        }
        let topic_id = latest
            .map(|question| question.topic_id.clone())
            .ok_or_else(|| "A linked question is missing from this session.".to_string())?;
        if !session.topics.contains_key(&topic_id) {
            return Err("That problem is no longer in this session.".to_string());
        }
        TopicDecision::Explicit {
            topic_id,
            reply_ids: ids.clone(),
        }
    } else {
        classify_topic(session, &text, reply_target.as_ref())?
    };
    let decision = if automatic && matches!(&decision, TopicDecision::Ambiguous) {
        TopicDecision::New
    } else {
        decision
    };
    if matches!(&decision, TopicDecision::Ambiguous) {
        let mut prompt = GroundingPrompt::empty(
            GroundingPromptKind::ReplyTo,
            "Choose whether this message continues a problem or starts a new one.",
        );
        prompt.topics = topic_summaries(session);
        return Ok(PreparedQuestion {
            outcome: SendQuestionOutcome::prompt(SendStatus::NeedsReplyTo, prompt),
            snapshot: None,
            task: None,
        });
    }

    let linked_snippet = match &linked_code {
        Some(reference) => Some(linked_snippet_from_ref(session, reference)?),
        None => None,
    };

    let question_seq = session.next_question_seq.wrapping_add(1).max(1);
    let question_id = format!("Q{question_seq}");
    let record_seq = session.next_record_seq.wrapping_add(1).max(1);
    let record_id = format!("R{record_seq}");
    let attempt_seq = session.next_attempt_seq.wrapping_add(1).max(1);
    let attempt_id = format!("A{attempt_seq}");
    let new_topic_seq = session.next_topic_seq.wrapping_add(1).max(1);
    let new_topic_id = format!("T{new_topic_seq}");

    let (target_topic_id, mut problem_candidate, problem_changed, reply_to_ids, new_topic) =
        match decision {
            TopicDecision::New => {
                let candidate = new_problem_record(&new_topic_id, &question_id, &text);
                (new_topic_id.clone(), candidate, true, Vec::new(), true)
            }
            TopicDecision::Topic(topic_id) => {
                let existing = session.topics.get(&topic_id).ok_or_else(|| {
                    "That problem is no longer in this session.".to_string()
                })?;
                let (candidate, changed) =
                    apply_problem_updates(existing, &question_id, &text);
                let reply_ids: Vec<String> =
                    last_question_id_for_topic(session, &topic_id)
                        .into_iter()
                        .collect();
                (topic_id, candidate, changed, reply_ids, false)
            }
            TopicDecision::Explicit { topic_id, reply_ids } => {
                let existing = session.topics.get(&topic_id).ok_or_else(|| {
                    "That problem is no longer in this session.".to_string()
                })?;
                let (candidate, changed) =
                    apply_problem_updates(existing, &question_id, &text);
                (topic_id, candidate, changed, reply_ids, false)
            }
            TopicDecision::Ambiguous => unreachable!(),
        };
    validate_reply_to_ids(session, &question_id, &reply_to_ids)?;

    let effective_mode = session.response_override;
    let language_preference = session.code_language_preference.clone();

    let mut auto_project_id: Option<String> = None;
    if !local_spoken_unknown && session.context_scope == ContextScope::InterviewContext {
        let analysis = analyze_grounding(session, &text);
        auto_project_id = analysis.auto_project_id;
        if let Some(prompt) = analysis.prompt.filter(|_| !automatic) {
            let status = match prompt.kind {
                GroundingPromptKind::ReplyTo => SendStatus::NeedsReplyTo,
                GroundingPromptKind::ProjectChoice => SendStatus::NeedsProjectChoice,
                GroundingPromptKind::TechnologyChoice => SendStatus::NeedsTechnologyChoice,
                GroundingPromptKind::AskDatabase => SendStatus::NeedsDatabaseClarification,
                GroundingPromptKind::Conflict => SendStatus::NeedsConflictResolution,
                GroundingPromptKind::ScopeChoice => SendStatus::NeedsScopeChoice,
            };
            return Ok(PreparedQuestion {
                outcome: SendQuestionOutcome::prompt(status, prompt),
                snapshot: None,
                task: None,
            });
        }
    }

    let previous_selected = session.selected_project_id.clone();
    if let Some(project_id) = &auto_project_id {
        session.selected_project_id = Some(project_id.clone());
    }

    let built: Option<BuiltContext> = if local_spoken_unknown {
        None
    } else {
        let dispatch = DispatchQuestion {
            question_id: question_id.as_str(),
            record_id: record_id.as_str(),
            text: text.as_str(),
            response_mode: effective_mode,
            language_preference: language_preference.as_deref(),
            topic_id: target_topic_id.as_str(),
            reply_to_ids: reply_to_ids.as_slice(),
            linked_snippet: linked_snippet.as_ref(),
            problem_override: Some(&problem_candidate),
        };
        match context::build_dispatch_context(
            session,
            &dispatch,
            image_estimated_tokens.unwrap_or(0),
            has_screenshot,
        ) {
            Ok(context) => Some(context),
            Err(error) => {
                restore_selection(session, previous_selected.clone());
                return Err(context_error_message(error));
            }
        }
    };
    let context_ready_at = metrics::session_now_ms(session);

    let snippet_bytes = linked_snippet
        .as_ref()
        .map(|snippet| snippet.code.len())
        .unwrap_or(0);
    let base_memory_after = memory_before
        .used_bytes
        .saturating_add(text.len())
        .saturating_add(snippet_bytes);
    let available_answer_bytes = SESSION_MEMORY_LIMIT_BYTES
        .saturating_sub(base_memory_after)
        .min(MAX_ANSWER_BYTES);
    if !local_spoken_unknown && available_answer_bytes == 0 {
        restore_selection(session, previous_selected.clone());
        return Ok(PreparedQuestion {
            outcome: SendQuestionOutcome::memory_limit(
                "The session reached its in-memory limit. Existing text is preserved; End Session releases it."
                    .to_string(),
            ),
            snapshot: None,
            task: None,
        });
    }

    let pending_screenshot = if let Some(meta) = screenshot_meta.as_ref() {
        let taken = session
            .screenshot
            .take()
            .filter(|pending| pending.revision == meta.0);
        let Some(taken) = taken else {
            restore_selection(session, previous_selected.clone());
            return Err(
                "The screenshot changed or is no longer available. Review the preview before sending."
                    .to_string(),
            );
        };
        Some(taken)
    } else {
        None
    };
    let screenshot_marker = pending_screenshot.as_ref().map(|pending| ScreenshotMarker {
        width: pending.width,
        height: pending.height,
        mime_type: pending.mime_type.clone(),
    });
    let answer_image = pending_screenshot.map(|pending| AnswerImage {
        mime_type: pending.mime_type,
        bytes: pending.bytes,
    });

    let record_source = if record_as_speech || speech_draft_id.is_some() {
        RecordSource::SpeechDraft
    } else {
        RecordSource::TypedMessage
    };
    if let Some(draft_id) = speech_draft_id.as_deref() {
        listening::remove_draft_for_submission(session, draft_id)?;
    }

    // Commit the replacement only after validation and context construction succeed.
    if replace_current {
        retire_active_attempt(session, "Stopped when a new message was sent.");
    }
    session.next_question_seq = question_seq;
    session.next_attempt_seq = attempt_seq;
    session.next_record_seq = record_seq;
    if new_topic {
        session.next_topic_seq = new_topic_seq;
        session.topics.insert(target_topic_id.clone(), problem_candidate);
        session.topic_order.push(target_topic_id.clone());
    } else if problem_changed {
        session.topics.insert(target_topic_id.clone(), problem_candidate);
    }
    session.active_topic_id = Some(target_topic_id.clone());
    session.response_override = ResponseMode::Auto;

    session.records.push(Record {
        record_id: record_id.clone(),
        session_id,
        sequence: record_seq,
        source: record_source,
        text: text.clone(),
        revision: 1,
        state: RecordState::Committed,
        linked_question_id: Some(question_id.clone()),
        linked_record_id: None,
    });

    let question_index = session.questions.len();
    session.questions.push(QuestionRecord {
        id: question_id.clone(),
        record_id: record_id.clone(),
        sequence: question_seq,
        topic_id: target_topic_id.clone(),
        reply_to_ids: reply_to_ids.clone(),
        text: text.clone(),
        language_preference: language_preference.clone(),
        response_mode: effective_mode,
        linked_snippet: linked_snippet.clone(),
        note: None,
        attempts: Vec::new(),
        local_notice: if local_spoken_unknown {
            Some(LocalNoticeKind::SpokenUnknown)
        } else {
            None
        },
        withdrawn: false,
        screenshot: screenshot_marker,
        missed_by_user: false,
    });

    bump_context_revision(session);
    // Starting a turn cannot change the completed answers in the recap.
    // Refresh on valid completion or invalidation, outside the send path.
    session.cache.context_revision = session.context_revision;

    let mut task_data: Option<(
        String,
        String,
        String,
        u64,
        AnswerProvider,
        ModelInfo,
        Vec<String>,
        bool,
        GeminiThinkingSetting,
        u64,
        usize,
        watch::Receiver<bool>,
        Option<AnswerImage>,
        bool,
        Instant,
    )> = None;

    if local_spoken_unknown {
        let attempt = AnswerAttempt {
            id: attempt_id.clone(),
            sequence: attempt_seq,
            status: AttemptStatus::Completed,
            text: "I don't have a confirmed record of what was said aloud. Choose I said… to add the wording you reported, or show the last suggestion locally. A suggestion is not treated as your words.".to_string(),
            delta_seq: 0,
            error_code: None,
            message: None,
            retry_after_secs: None,
            retry_available_at_ms: None,
            context_changed: false,
            origin: AttemptOrigin::LocalNotice,
            response_mode: effective_mode,
            language_preference: language_preference.clone(),
            provider: None,
            model_id: None,
            model_name: None,
            prefer_low_latency: false,
            gemini_thinking: GeminiThinkingSetting::ProviderDefault,
            sources: Vec::new(),
            timing: AttemptTiming::default(),
            usage: None,
            automatic: false,
            context_revision: session.context_revision,
            operation_id: 0,
        };
        session.questions[question_index].attempts.push(attempt);
    } else {
        let operation_id = session.next_operation_id.wrapping_add(1).max(1);
        session.next_operation_id = operation_id;
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let context = built.expect("provider context built");
        let compact_context = context.compact;
        let estimated_input_tokens = context
            .input_tokens
            .saturating_sub(image_estimated_tokens.unwrap_or(0));
        let attempt_timing = AttemptTiming {
            request_started_at_session_ms: Some(approved_at),
            approved_at_session_ms: Some(approved_at),
            context_ready_at_session_ms: Some(context_ready_at),
            final_transcript_at_session_ms: timing.finalized_transcript_ms,
            estimated_last_word_end_session_ms: timing.last_word_end_ms,
            decision_start_at_session_ms: timing.decision_start_ms,
            decision_ready_at_session_ms: timing.decision_ready_ms,
            guard_end_at_session_ms: timing.guard_end_ms,
            guard_ms: timing.guard_ms,
            queue_enter_at_session_ms: timing.queue_enter_ms,
            queue_exit_at_session_ms: timing.queue_exit_ms,
            route: timing.route.clone(),
            provisional_reused: timing.provisional_reused,
            decision_requests: timing.decision_requests,
            input_type: Some(if has_screenshot {
                "screenshot".to_string()
            } else {
                "text".to_string()
            }),
            queued: timing.queued || timing.queue_enter_ms.is_some(),
            scope_at_dispatch: Some(metrics::scope_code(session.context_scope).to_string()),
            compact_context,
            estimated_input_tokens,
            image_estimated_tokens,
            connection_reused: None,
            ..AttemptTiming::default()
        };
        let attempt = AnswerAttempt {
            id: attempt_id.clone(),
            sequence: attempt_seq,
            status: AttemptStatus::Starting,
            text: String::new(),
            delta_seq: 0,
            error_code: None,
            message: None,
            retry_after_secs: None,
            retry_available_at_ms: None,
            context_changed: false,
            origin: AttemptOrigin::Provider,
            response_mode: effective_mode,
            language_preference: language_preference.clone(),
            provider: Some(session.provider),
            model_id: Some(session.model.id.clone()),
            model_name: Some(session.model.name.clone()),
            prefer_low_latency: session.prefer_low_latency,
            gemini_thinking: session.gemini_thinking,
            sources: context.sources.clone(),
            timing: attempt_timing,
            usage: None,
            automatic,
            context_revision: session.context_revision,
            operation_id,
        };
        session.questions[question_index].attempts.push(attempt);
        if automatic {
            session.metrics.reliability.auto_sends = session
                .metrics
                .reliability
                .auto_sends
                .saturating_add(1);
        }
        session.active_answer = Some(ActiveAnswer {
            question_id: question_id.clone(),
            attempt_id: attempt_id.clone(),
            operation_id,
            cancel_tx,
        });
        task_data = Some((
            question_id.clone(),
            attempt_id.clone(),
            target_topic_id.clone(),
            operation_id,
            session.provider,
            session.model.clone(),
            context.parts,
            session.prefer_low_latency,
            session.gemini_thinking,
            session.credential_revision,
            available_answer_bytes,
            cancel_rx,
            answer_image,
            effective_mode == ResponseMode::CodeOnly,
            session.started_at,
        ));
    }

    if let Some(submission) = submission_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if session.claimed_submissions.len() > 512 {
            session.claimed_submissions.clear();
        }
        session.claimed_submissions.insert(submission.to_string());
    }

    bump_revision(session);
    let snapshot = snapshot_of(session);
    let task = task_data.map(
        |(
            question_id,
            attempt_id,
            _topic_id,
            operation_id,
            provider,
            model,
            parts,
            prefer_low_latency,
            gemini_thinking,
            credential_revision,
            max_answer_bytes,
            cancel_rx,
            image,
            code_only,
            session_started_at,
        )| PendingAnswerTask {
            session_id,
            question_id,
            attempt_id,
            operation_id,
            provider,
            model,
            parts,
            prefer_low_latency,
            gemini_thinking,
            credential_revision,
            max_answer_bytes,
            cancel_rx,
            image,
            code_only,
            session_started_at,
            sink: sink.clone(),
        },
    );
    Ok(PreparedQuestion {
        outcome: SendQuestionOutcome::accepted(),
        snapshot: Some(snapshot),
        task,
    })
}

pub(crate) fn finish_prepared(
    app: &AppHandle,
    state: &AppState,
    prepared: PreparedQuestion,
    sink: AnswerSink,
) -> Result<SendQuestionOutcome, String> {
    let PreparedQuestion {
        outcome,
        snapshot,
        task,
    } = prepared;
    if let Some(snapshot) = snapshot {
        if !sink.send(AnswerChannelEvent::Accepted { snapshot }) {
            if let Some(task) = task.as_ref() {
                fail_accepted_attempt(
                    state,
                    task.session_id,
                    &task.question_id,
                    &task.attempt_id,
                    task.operation_id,
                );
            }
            return Err("The session view could not be updated.".to_string());
        }
    }
    if let Some(task) = task {
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            run_answer_task(app_handle, task).await;
        });
    }
    Ok(outcome)
}

pub fn send_question(
    app: &AppHandle,
    state: &AppState,
    session_id: u64,
    text: String,
    reply_target: Option<ReplyTargetInput>,
    linked_code: Option<LinkedCodeRef>,
    base_revision: u64,
    allow_personal_in_problem_only: bool,
    speech_draft_id: Option<String>,
    screenshot_revision: Option<u64>,
    options: SendOptions,
    channel: Channel<AnswerChannelEvent>,
) -> Result<SendQuestionOutcome, String> {
    let sink = AnswerSink::from_channel(channel);
    let prepared = {
        let mut store = lock_store(state);
        let session = session_mut(&mut store, session_id, Some(base_revision))?;
        let timing = if screenshot_revision.is_some() {
            DispatchTimingInput::for_screenshot()
        } else {
            DispatchTimingInput::for_text()
        };
        let input = DispatchInput {
            text,
            speech_draft_id,
            record_as_speech: options.record_as_speech,
            reply_target,
            forced_reply_to_ids: options.reply_to_ids,
            forced_new_topic: false,
            linked_code,
            allow_personal_in_problem_only,
            automatic: false,
            base_revision: Some(base_revision),
            submission_id: options.submission_id,
            timing,
            screenshot_revision,
        };
        prepare_message_locked(session, session_id, input, sink.clone(), options.replace_current)?
    };
    let local_reply = prepared.task.is_none() && prepared.outcome.status == SendStatus::Accepted;
    let outcome = finish_prepared(app, state, prepared, sink)?;
    if local_reply {
        automation::dispatch_transcripts(app, session_id);
    }
    Ok(outcome)
}

pub fn send_question_from_send_now(
    app: &AppHandle,
    state: &AppState,
    session_id: u64,
    text: String,
    _base_revision: u64,
    channel: Channel<AnswerChannelEvent>,
) -> Result<SendQuestionOutcome, String> {
    let sink = AnswerSink::from_channel(channel);
    let prepared = {
        let mut store = lock_store(state);
        let session = session_mut(&mut store, session_id, None)?;
        let input = DispatchInput {
            text,
            speech_draft_id: None,
            record_as_speech: true,
            reply_target: None,
            forced_reply_to_ids: None,
            forced_new_topic: false,
            linked_code: None,
            allow_personal_in_problem_only: false,
            automatic: false,
            base_revision: None,
            submission_id: None,
            timing: DispatchTimingInput::for_text(),
            screenshot_revision: None,
        };
        prepare_dispatch_locked(session, session_id, input, sink.clone())?
    };
    finish_prepared(app, state, prepared, sink)
}

pub fn send_queued_automatic(
    app: &AppHandle,
    state: &AppState,
    session_id: u64,
    base_revision: u64,
    channel: Channel<AnswerChannelEvent>,
) -> Result<SendQuestionOutcome, String> {
    let sink = AnswerSink::from_channel(channel);
    let prepared = {
        let mut store = lock_store(state);
        let session = session_mut(&mut store, session_id, Some(base_revision))?;
        let queued = session
            .listening
            .automation
            .queued
            .take()
            .ok_or_else(|| "There is no queued automatic question to send.".to_string())?;
        if session.active_answer.is_some() {
            retire_active_attempt(
                session,
                "Stopped so the queued question could be sent.",
            );
        }
        let mut queued_timing = queued.spec.timing.clone();
        queued_timing.queue_exit_ms = Some(metrics::session_now_ms(session));
        queued_timing.queued = true;
        let held_timing = metrics::AutoGroupTiming::from_dispatch(&queued_timing);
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
            automatic: false,
            base_revision: None,
            submission_id: None,
            timing: queued_timing,
            screenshot_revision: None,
        };
        match prepare_dispatch_locked(session, session_id, input, sink.clone()) {
            Ok(prepared) => prepared,
            Err(reason) => {
                let gap_value = session.listening.gap;
                let draft_id = listening::add_draft_full(
                    session,
                    queued.spec.text.as_str(),
                    listening::SpeechDraftOrigin::FinalTurn,
                    true,
                    gap_value,
                    true,
                    Some(reason.clone()),
                    Some(HoldKind::QueuedContextChanged),
                    Vec::new(),
                    None,
                    None,
                    Some(queued.spec.route.as_str().to_string()),
                );
                if draft_id.is_some() {
                    session.metrics.reliability.held_drafts = session
                        .metrics
                        .reliability
                        .held_drafts
                        .saturating_add(1);
                    let _ = metrics::record_held_turn(
                        session,
                        HoldKind::QueuedContextChanged,
                        false,
                        &held_timing,
                    );
                }
                bump_revision(session);
                session.listening.touch();
                return Err(if draft_id.is_some() {
                    format!("{reason} The queued speech was kept as a draft for review.")
                } else {
                    reason
                });
            }
        }
    };
    finish_prepared(app, state, prepared, sink)
}

pub fn clear_queued_automatic(
    state: &AppState,
    session_id: u64,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    if session.listening.automation.queued.take().is_none() {
        return Err("There is no queued automatic question to cancel.".to_string());
    }
    bump_revision(session);
    session.listening.touch();
    Ok(snapshot_of(session))
}

pub fn merge_and_regenerate(
    app: &AppHandle,
    state: &AppState,
    session_id: u64,
    draft_id: String,
    base_revision: u64,
    channel: Channel<AnswerChannelEvent>,
) -> Result<SendQuestionOutcome, String> {
    let sink = AnswerSink::from_channel(channel);
    let prepared = {
        let mut store = lock_store(state);
        let session = session_mut(&mut store, session_id, Some(base_revision))?;
        let draft = session
            .listening
            .drafts
            .iter()
            .find(|draft| draft.id == draft_id)
            .cloned()
            .ok_or_else(|| "That speech draft is no longer available.".to_string())?;
        let target_id = draft
            .merge_target_question_id
            .clone()
            .ok_or_else(|| "This draft does not have an earlier question to merge with.".to_string())?;
        let merged_text = draft
            .merge_preview
            .clone()
            .unwrap_or_else(|| {
                let original = session
                    .questions
                    .iter()
                    .find(|question| question.id == target_id)
                    .map(|question| question.text.clone())
                    .unwrap_or_default();
                format!("{original}\n\nAdditional constraint or correction: {}", draft.text)
            });
        if session.active_answer.is_some() {
            retire_active_attempt(
                session,
                "Retired so the merged request could be regenerated.",
            );
        }
        // Retire the obsolete target suggestion outside future context.
        if let Some(question) = session
            .questions
            .iter_mut()
            .find(|question| question.id == target_id)
        {
            if let Some(attempt) = question.attempts.iter_mut().rev().find(|attempt| {
                attempt.origin == AttemptOrigin::Provider && attempt.status == AttemptStatus::Completed
            }) {
                attempt.context_changed = true;
            }
        }
        invalidate_context_after_change(session, false);
        session.listening.drafts.retain(|entry| entry.id != draft_id);
        session.listening.touch();
        let input = DispatchInput {
            text: merged_text,
            speech_draft_id: None,
            record_as_speech: true,
            reply_target: None,
            forced_reply_to_ids: None,
            forced_new_topic: false,
            linked_code: None,
            allow_personal_in_problem_only: false,
            automatic: false,
            base_revision: None,
            submission_id: None,
            timing: DispatchTimingInput::for_text(),
            screenshot_revision: None,
        };
        // Explicitly reply to the merged target question.
        let input = DispatchInput {
            forced_reply_to_ids: Some(vec![target_id]),
            ..input
        };
        match prepare_dispatch_locked(session, session_id, input, sink.clone()) {
            Ok(prepared) => prepared,
            Err(reason) => {
                let _ = listening::add_draft_full(
                    session,
                    draft.text.as_str(),
                    draft.origin,
                    true,
                    draft.gap,
                    true,
                    Some(reason.clone()),
                    Some(HoldKind::ConstraintAfterDispatch),
                    draft.reference_candidates.clone(),
                    draft.merge_target_question_id.clone(),
                    draft.merge_preview.clone(),
                    draft.detected_route.clone(),
                );
                bump_revision(session);
                return Err(reason);
            }
        }
    };
    finish_prepared(app, state, prepared, sink)
}

pub fn abort_answer(
    state: &AppState,
    session_id: u64,
    attempt_id: String,
) -> Result<(), String> {
    let mut store = lock_store(state);
    let Some(session) = store.active.as_mut() else {
        return Ok(());
    };
    if session.id != session_id {
        return Err("The session changed before the answer could be stopped.".to_string());
    }
    let matches = session
        .active_answer
        .as_ref()
        .map(|active| active.attempt_id == attempt_id)
        .unwrap_or(false);
    if matches {
        if let Some(active) = &session.active_answer {
            let _ = active.cancel_tx.send(true);
        }
        session.response_override = ResponseMode::Auto;
    }
    Ok(())
}

pub fn retry_answer(
    app: &AppHandle,
    state: &AppState,
    session_id: u64,
    question_id: String,
    base_revision: u64,
    channel: Channel<AnswerChannelEvent>,
) -> Result<(), String> {
    let sink = AnswerSink::from_channel(channel);
    let (snapshot, task) = {
        let mut store = lock_store(state);
        let session = session_mut(&mut store, session_id, Some(base_revision))?;
        if session.active_answer.is_some() {
            return Err("Abort the current answer before retrying.".to_string());
        }
        let question_index = session
            .questions
            .iter()
            .position(|question| question.id == question_id)
            .ok_or_else(|| "That question is not in this session.".to_string())?;
        let (question_text, question_record_id, question_mode, question_language, question_topic, question_reply_to, question_snippet, latest_attempt, question_screenshot) = {
            let question = &session.questions[question_index];
            let latest = question
                .attempts
                .last()
                .cloned()
                .ok_or_else(|| "There is no answer attempt to retry.".to_string())?;
            (
                question.text.clone(),
                question.record_id.clone(),
                question.response_mode,
                question.language_preference.clone(),
                question.topic_id.clone(),
                question.reply_to_ids.clone(),
                question.linked_snippet.clone(),
                latest,
                question.screenshot.clone(),
            )
        };
        if latest_attempt.origin == AttemptOrigin::LocalNotice {
            return Err("There is nothing to retry for this local notice.".to_string());
        }
        if question_screenshot.is_some() {
            return Err(
                "This question used a screenshot that is no longer available. Retake the screenshot or paste the text to ask again."
                    .to_string(),
            );
        }
        if latest_attempt.status.is_active() {
            return Err("An answer is already in progress for this question.".to_string());
        }
        if latest_attempt.status == AttemptStatus::Completed && !latest_attempt.context_changed {
            return Err("This answer is already complete.".to_string());
        }
        if latest_attempt.error_code == Some(AnswerErrorCode::RateLimited) {
            if let Some(until) = latest_attempt.retry_available_at_ms {
                let now = now_epoch_ms();
                if now < until {
                    let seconds = (until - now).div_ceil(1000);
                    return Err(format!(
                        "Wait {seconds} seconds before retrying this rate-limited request."
                    ));
                }
            }
        }
        if session.context_scope == ContextScope::InterviewContext
            && is_personal_database_question(question_text.as_str())
        {
            if let Some(conflict) = compute_grounding_conflict(session) {
                if !conflict.acknowledged {
                    return Err(
                        "Resolve the project fact conflict before retrying this question."
                            .to_string(),
                    );
                }
            }
        }
        let memory = compute_memory_usage(session);
        if memory.exceeded
            || memory.used_bytes.saturating_add(1024) > SESSION_MEMORY_LIMIT_BYTES
        {
            return Err(
                "The session reached its in-memory limit. Existing text is preserved; End Session releases it."
                    .to_string(),
            );
        }
        let problem = session
            .topics
            .get(&question_topic)
            .cloned()
            .ok_or_else(|| "That problem is no longer in this session.".to_string())?;
        let dispatch = DispatchQuestion {
            question_id: question_id.as_str(),
            record_id: question_record_id.as_str(),
            text: question_text.as_str(),
            response_mode: question_mode,
            language_preference: question_language.as_deref(),
            topic_id: question_topic.as_str(),
            reply_to_ids: question_reply_to.as_slice(),
            linked_snippet: question_snippet.as_ref(),
            problem_override: Some(&problem),
        };
        let approved_at = metrics::session_now_ms(session);
        let built = context::build_dispatch_context(session, &dispatch, 0, false)
            .map_err(context_error_message)?;
        let context_ready_at = metrics::session_now_ms(session);
        let compact_context = built.compact;
        let estimated_input_tokens = built.input_tokens;
        let max_answer_bytes = MAX_ANSWER_BYTES
            .min(SESSION_MEMORY_LIMIT_BYTES.saturating_sub(memory.used_bytes));
        if max_answer_bytes == 0 {
            return Err(
                "The session reached its in-memory limit. Existing text is preserved; End Session releases it."
                    .to_string(),
            );
        }
        let attempt_seq = session.next_attempt_seq.wrapping_add(1).max(1);
        let attempt_id = format!("A{attempt_seq}");
        let operation_id = session.next_operation_id.wrapping_add(1).max(1);
        session.next_attempt_seq = attempt_seq;
        session.next_operation_id = operation_id;
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let attempt = AnswerAttempt {
            id: attempt_id.clone(),
            sequence: attempt_seq,
            status: AttemptStatus::Starting,
            text: String::new(),
            delta_seq: 0,
            error_code: None,
            message: None,
            retry_after_secs: None,
            retry_available_at_ms: None,
            context_changed: false,
            origin: AttemptOrigin::Provider,
            response_mode: question_mode,
            language_preference: question_language.clone(),
            provider: Some(session.provider),
            model_id: Some(session.model.id.clone()),
            model_name: Some(session.model.name.clone()),
            prefer_low_latency: session.prefer_low_latency,
            gemini_thinking: session.gemini_thinking,
            sources: built.sources.clone(),
            timing: AttemptTiming {
                request_started_at_session_ms: Some(approved_at),
                approved_at_session_ms: Some(approved_at),
                context_ready_at_session_ms: Some(context_ready_at),
                input_type: Some("text".to_string()),
                scope_at_dispatch: Some(metrics::scope_code(session.context_scope).to_string()),
                compact_context,
                estimated_input_tokens,
                ..AttemptTiming::default()
            },
            usage: None,
            automatic: false,
            context_revision: session.context_revision,
            operation_id,
        };
        session.questions[question_index].attempts.push(attempt);
        session.active_answer = Some(ActiveAnswer {
            question_id: question_id.clone(),
            attempt_id: attempt_id.clone(),
            operation_id,
            cancel_tx,
        });
        bump_revision(session);
        let snapshot = snapshot_of(session);
        let task = PendingAnswerTask {
            session_id,
            question_id,
            attempt_id,
            operation_id,
            provider: session.provider,
            model: session.model.clone(),
            parts: built.parts,
            prefer_low_latency: session.prefer_low_latency,
            gemini_thinking: session.gemini_thinking,
            credential_revision: session.credential_revision,
            max_answer_bytes,
            cancel_rx,
            image: None,
            code_only: question_mode == ResponseMode::CodeOnly,
            session_started_at: session.started_at,
            sink: sink.clone(),
        };
        (snapshot, task)
    };
    if !sink.send(AnswerChannelEvent::Accepted { snapshot }) {
        fail_accepted_attempt(
            state,
            task.session_id,
            &task.question_id,
            &task.attempt_id,
            task.operation_id,
        );
        return Err("The session view could not be updated.".to_string());
    }
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        run_answer_task(app_handle, task).await;
    });
    Ok(())
}

pub fn begin_note_edit(state: &AppState, session_id: u64) -> Result<(), String> {
    let mut store = lock_store(state);
    let session = store
        .active
        .as_mut()
        .ok_or_else(|| "No active session.".to_string())?;
    if session.id != session_id {
        return Err("The session changed before note editing could be paused.".to_string());
    }
    session.automation_held = true;
    automation::invalidate_pending(
        session,
        "Note editing paused automatic dispatch. Review any unsent speech before sending.",
    );
    Ok(())
}

pub fn save_i_said(
    state: &AppState,
    session_id: u64,
    question_id: String,
    text: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let text = validate_note_text(&text)?;
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    if compute_memory_usage(session)
        .used_bytes
        .saturating_add(text.len())
        > SESSION_MEMORY_LIMIT_BYTES
    {
        return Err(
            "The session reached its in-memory limit. Existing text is preserved; End Session releases it."
                .to_string(),
        );
    }
    let question_index = session
        .questions
        .iter()
        .position(|question| question.id == question_id)
        .ok_or_else(|| "That question is not in this session.".to_string())?;
    let existing_note = session.questions[question_index].note.clone();
    let (record_id, revision, source, linked_attempt_id, identical) = match existing_note {
        Some(note) => {
            if note.text == text && note.source == NoteSource::Typed {
                return Ok(snapshot_of(session));
            }
            let revision = update_note_record(
                session,
                note.record_id.as_str(),
                text.clone(),
                question_id.as_str(),
            );
            let keep_confirmed = note.source == NoteSource::ConfirmedSuggestion
                && note.text == text;
            let source = if keep_confirmed {
                NoteSource::ConfirmedSuggestion
            } else {
                NoteSource::Typed
            };
            let linked_attempt_id = if keep_confirmed {
                note.linked_attempt_id.clone()
            } else {
                None
            };
            let identical = keep_confirmed && note.identical_to_suggestion;
            (
                note.record_id,
                revision,
                source,
                linked_attempt_id,
                identical,
            )
        }
        None => {
            let record_id = add_record(
                session,
                RecordSource::ISaidNote,
                text.clone(),
                Some(question_id.clone()),
                None,
            );
            (record_id, 1, NoteSource::Typed, None, false)
        }
    };
    session.questions[question_index].note = Some(ISaidNote {
        record_id,
        question_id: question_id.clone(),
        text,
        source,
        linked_attempt_id,
        identical_to_suggestion: identical,
        revision,
    });
    session.automation_held = true;
    invalidate_context_after_change(session, true);
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn remove_i_said(
    state: &AppState,
    session_id: u64,
    question_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let question_index = session
        .questions
        .iter()
        .position(|question| question.id == question_id)
        .ok_or_else(|| "That question is not in this session.".to_string())?;
    let Some(note) = session.questions[question_index].note.clone() else {
        return Err("No I said note is saved for this question.".to_string());
    };
    if let Some(record) = session
        .records
        .iter_mut()
        .find(|record| record.record_id == note.record_id)
    {
        record.state = RecordState::Removed;
        record.text.clear();
        record.revision = record.revision.saturating_add(1);
    }
    session.questions[question_index].note = None;
    session.automation_held = true;
    invalidate_context_after_change(session, true);
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn confirm_used_answer(
    state: &AppState,
    session_id: u64,
    question_id: String,
    attempt_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let question_index = session
        .questions
        .iter()
        .position(|question| question.id == question_id)
        .ok_or_else(|| "That question is not in this session.".to_string())?;
    let attempt_text = {
        let question = &session.questions[question_index];
        let attempt = question
            .attempts
            .iter()
            .find(|attempt| attempt.id == attempt_id)
            .ok_or_else(|| "That suggestion is not in this session.".to_string())?;
        if attempt.origin != AttemptOrigin::Provider
            || attempt.status != AttemptStatus::Completed
            || attempt.text.trim().is_empty()
        {
            return Err(
                "I used this answer is available only for a completed suggestion.".to_string(),
            );
        }
        attempt.text.clone()
    };
    if compute_memory_usage(session)
        .used_bytes
        .saturating_add(attempt_text.len())
        > SESSION_MEMORY_LIMIT_BYTES
    {
        return Err(
            "The session reached its in-memory limit. Existing text is preserved; End Session releases it."
                .to_string(),
        );
    }
    let existing_note = session.questions[question_index].note.clone();
    let (record_id, revision) = match existing_note {
        Some(note) => {
            let revision = update_note_record(
                session,
                note.record_id.as_str(),
                attempt_text.clone(),
                question_id.as_str(),
            );
            (note.record_id, revision)
        }
        None => {
            let record_id = add_record(
                session,
                RecordSource::ISaidNote,
                attempt_text.clone(),
                Some(question_id.clone()),
                None,
            );
            (record_id, 1)
        }
    };
    session.questions[question_index].note = Some(ISaidNote {
        record_id,
        question_id: question_id.clone(),
        text: attempt_text,
        source: NoteSource::ConfirmedSuggestion,
        linked_attempt_id: Some(attempt_id),
        identical_to_suggestion: true,
        revision,
    });
    session.automation_held = true;
    invalidate_context_after_change(session, true);
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn select_session_project(
    state: &AppState,
    session_id: u64,
    project_id: Option<String>,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    if let Some(id) = &project_id {
        let valid = session
            .resume_index
            .as_ref()
            .zip(session.resume_text.as_deref())
            .and_then(|(index, text)| index.project_detail(id, text))
            .is_some();
        if !valid {
            return Err("That project is not in the reviewed résumé index.".to_string());
        }
    }
    if session.selected_project_id == project_id {
        return Ok(snapshot_of(session));
    }
    session.selected_project_id = project_id;
    invalidate_context_after_change(session, true);
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn set_project_technology_choice(
    state: &AppState,
    session_id: u64,
    project_id: String,
    technology: Option<String>,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let detail = session
        .resume_index
        .as_ref()
        .zip(session.resume_text.as_deref())
        .and_then(|(index, text)| index.project_detail(project_id.as_str(), text))
        .ok_or_else(|| "That project is not in the reviewed résumé index.".to_string())?;
    let cleaned = match technology {
        Some(value) => {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                return Err("Choose a technology for this project.".to_string());
            }
            if trimmed.chars().any(|character| character.is_control()) {
                return Err("The technology choice contains control characters.".to_string());
            }
            let matches_project = detail
                .technologies
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(trimmed.as_str()))
                || effective_project_dbs(session, &detail)
                    .iter()
                    .any(|entry| entry.eq_ignore_ascii_case(trimmed.as_str()));
            if !matches_project {
                return Err("That technology is not linked to the selected project.".to_string());
            }
            Some(trimmed)
        }
        None => None,
    };
    if session.project_tech_choices.get(&project_id) == cleaned.as_ref() {
        return Ok(snapshot_of(session));
    }
    match cleaned {
        Some(value) => {
            session.project_tech_choices.insert(project_id, value);
        }
        None => {
            session.project_tech_choices.remove(&project_id);
        }
    }
    invalidate_context_after_change(session, true);
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn add_project_correction(
    state: &AppState,
    session_id: u64,
    project_id: String,
    text: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let text = validate_correction_text(&text)?;
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    if compute_memory_usage(session)
        .used_bytes
        .saturating_add(text.len())
        > SESSION_MEMORY_LIMIT_BYTES
    {
        return Err(
            "The session reached its in-memory limit. Existing text is preserved; End Session releases it."
                .to_string(),
        );
    }
    let detail = session
        .resume_index
        .as_ref()
        .zip(session.resume_text.as_deref())
        .and_then(|(index, source)| index.project_detail(project_id.as_str(), source))
        .ok_or_else(|| "That project is not in the reviewed résumé index.".to_string())?;
    let next_correction = session.next_correction_seq.wrapping_add(1).max(1);
    session.next_correction_seq = next_correction;
    let correction_id = format!("C{next_correction}");
    let correction = ProjectCorrection {
        id: correction_id.clone(),
        project_id: detail.id.clone(),
        project_name: detail.name.clone(),
        text: text.clone(),
        original_passage: detail.passage.clone(),
    };
    session.corrections.push(correction);
    let _ = add_record(
        session,
        RecordSource::ProjectCorrection,
        text,
        None,
        Some(correction_id),
    );
    session.metrics.reliability.corrections = session
        .metrics
        .reliability
        .corrections
        .saturating_add(1);
    invalidate_context_after_change(session, true);
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn undo_project_correction(
    state: &AppState,
    session_id: u64,
    correction_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let before = session.corrections.len();
    session
        .corrections
        .retain(|correction| correction.id != correction_id);
    if session.corrections.len() == before {
        return Err("That project correction is no longer active.".to_string());
    }
    if let Some(record) = session
        .records
        .iter_mut()
        .find(|record| record.linked_record_id.as_deref() == Some(correction_id.as_str()))
    {
        record.state = RecordState::Removed;
        record.text.clear();
        record.revision = record.revision.saturating_add(1);
    }
    invalidate_context_after_change(session, true);
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn acknowledge_grounding_conflict(
    state: &AppState,
    session_id: u64,
    base_revision: u64,
    fingerprint: Option<String>,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let resolved = fingerprint
        .filter(|value| !value.trim().is_empty() && value.len() <= 128)
        .or_else(|| compute_grounding_conflict(session).map(|conflict| conflict.fingerprint));
    if let Some(resolved) = resolved {
        session.grounding_conflict_ack = Some(resolved);
        bump_revision(session);
    }
    Ok(snapshot_of(session))
}

pub fn set_response_override(
    state: &AppState,
    session_id: u64,
    mode: ResponseMode,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let coding_type = matches!(
        session.interview_type,
        InterviewType::Coding | InterviewType::Technical
    );
    if !coding_type && mode != ResponseMode::Auto {
        return Err(
            "Response format overrides apply to Coding and Technical sessions.".to_string(),
        );
    }
    if session.response_override == mode {
        return Ok(snapshot_of(session));
    }
    session.response_override = mode;
    if mode != ResponseMode::Auto {
        session.automation_held = true;
    }
    automation::invalidate_pending(
        session,
        "Response format changed; pending automatic work was invalidated. Fresh speech is required.",
    );
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn set_session_language(
    state: &AppState,
    session_id: u64,
    language: Option<String>,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let cleaned = match language {
        Some(value) => {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                if !valid_language_label(trimmed.as_str()) {
                    return Err(
                        "Keep the language preference to one line of 40 characters or fewer."
                            .to_string(),
                    );
                }
                Some(trimmed)
            }
        }
        None => None,
    };
    if session.code_language_preference == cleaned {
        return Ok(snapshot_of(session));
    }
    session.code_language_preference = cleaned;
    automation::invalidate_pending(
        session,
        "Code language preference changed; pending automatic work was invalidated. Fresh speech is required.",
    );
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn set_prefer_low_latency(
    state: &AppState,
    session_id: u64,
    enabled: bool,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    if enabled && session.provider != AnswerProvider::OpenRouter {
        return Err("Low-latency routing applies to OpenRouter requests only.".to_string());
    }
    if session.prefer_low_latency == enabled {
        return Ok(snapshot_of(session));
    }
    session.prefer_low_latency = enabled;
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn set_gemini_thinking(
    state: &AppState,
    session_id: u64,
    setting: GeminiThinkingSetting,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    if setting == GeminiThinkingSetting::Low
        && (session.provider != AnswerProvider::Gemini
            || !gemini_supports_lower_thinking(&session.model))
    {
        return Err(
            "A lower reasoning setting is not documented for this model and API.".to_string(),
        );
    }
    if session.gemini_thinking == setting {
        return Ok(snapshot_of(session));
    }
    session.gemini_thinking = setting;
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn set_session_model(
    state: &AppState,
    session_id: u64,
    model_id: String,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    let model = {
        let setup = lock_setup(state);
        if setup.setup_generation != session.setup_generation {
            return Err(
                "The setup changed before the model could be selected. End the session and start again."
                    .to_string(),
            );
        }
        let entry = setup
            .catalog_cache
            .get(&session.provider)
            .filter(|entry| {
                entry.setup_generation == session.setup_generation
                    && entry.credential_revision == session.credential_revision
            })
            .ok_or_else(|| {
                "The model catalog is not current. Refresh the catalog and try again.".to_string()
            })?;
        entry
            .models
            .iter()
            .find(|model| model.id.as_str() == model_id.as_str())
            .cloned()
            .ok_or_else(|| {
                "That model is not in the current catalog. Refresh and try again.".to_string()
            })?
    };
    let supports_lower = gemini_supports_lower_thinking(&model);
    session.model = model.clone();
    if session.provider == AnswerProvider::Gemini && !supports_lower {
        session.gemini_thinking = GeminiThinkingSetting::ProviderDefault;
    }
    {
        let mut setup = lock_setup(state);
        setup.selected_model = Some(model);
    }
    bump_revision(session);
    Ok(snapshot_of(session))
}

pub fn widen_session_scope(
    state: &AppState,
    session_id: u64,
    resume_reviewed: bool,
    job_description_reviewed: bool,
    base_revision: u64,
) -> Result<SessionSnapshot, String> {
    let mut store = lock_store(state);
    let session = session_mut(&mut store, session_id, Some(base_revision))?;
    if session.context_scope != ContextScope::ProblemOnly {
        return Err("The session already uses Interview context.".to_string());
    }
    if !resume_reviewed || !job_description_reviewed {
        return Err(
            "Review both the résumé and job description before widening disclosure.".to_string(),
        );
    }
    if session.resume_text.is_none() || session.jd_text.is_none() {
        return Err("The reviewed documents are not available in this session.".to_string());
    }
    session.context_scope = ContextScope::InterviewContext;
    context::rebuild_stable_cache(session);
    invalidate_context_after_change(session, true);
    bump_revision(session);
    Ok(snapshot_of(session))
}

#[derive(Clone)]
pub(crate) enum AnswerSink {
    Channel(Channel<AnswerChannelEvent>),
    Events { app: AppHandle },
}

impl AnswerSink {
    pub(crate) fn from_channel(channel: Channel<AnswerChannelEvent>) -> Self {
        Self::Channel(channel)
    }

    pub(crate) fn events(app: AppHandle) -> Self {
        Self::Events { app }
    }

    pub(crate) fn send(&self, event: AnswerChannelEvent) -> bool {
        match self {
            Self::Channel(channel) => channel.send(event).is_ok(),
            Self::Events { app } => app.emit("answer-channel", event).is_ok(),
        }
    }
}

pub(crate) struct DispatchInput {
    pub text: String,
    pub speech_draft_id: Option<String>,
    pub record_as_speech: bool,
    pub reply_target: Option<ReplyTargetInput>,
    pub forced_reply_to_ids: Option<Vec<String>>,
    pub forced_new_topic: bool,
    pub linked_code: Option<LinkedCodeRef>,
    pub allow_personal_in_problem_only: bool,
    pub automatic: bool,
    pub base_revision: Option<u64>,
    pub submission_id: Option<String>,
    pub timing: DispatchTimingInput,
    pub screenshot_revision: Option<u64>,
}

pub(crate) struct PreparedQuestion {
    pub outcome: SendQuestionOutcome,
    pub snapshot: Option<SessionSnapshot>,
    pub task: Option<PendingAnswerTask>,
}

pub(crate) struct PendingAnswerTask {
    pub session_id: u64,
    pub question_id: String,
    pub attempt_id: String,
    pub operation_id: u64,
    pub provider: AnswerProvider,
    pub model: ModelInfo,
    pub parts: Vec<String>,
    pub prefer_low_latency: bool,
    pub gemini_thinking: GeminiThinkingSetting,
    pub credential_revision: u64,
    pub max_answer_bytes: usize,
    pub cancel_rx: watch::Receiver<bool>,
    pub image: Option<AnswerImage>,
    pub code_only: bool,
    pub session_started_at: Instant,
    pub sink: AnswerSink,
}

pub fn warm_answer_connection(app: AppHandle, snapshot: &SessionSnapshot) {
    let (id, provider, revision) = (snapshot.session_id, snapshot.provider, snapshot.credential_revision);
    tauri::async_runtime::spawn(async move {
        if let Ok((transport, false)) = get_or_create_transport(&app, id, provider, revision).await {
            // Establish TLS on the same pooled client without sending a key or a prompt.
            let origin = match provider {
                AnswerProvider::OpenRouter => "https://openrouter.ai/",
                AnswerProvider::Gemini => "https://generativelanguage.googleapis.com/",
            };
            let _ = transport.client.head(origin).timeout(std::time::Duration::from_secs(3)).send().await;
        }
    });
}

fn simple_prompt(parts: &[String]) -> bool {
    let Some((_, text)) = parts.last().and_then(|part| part.split_once('\n')) else { return false };
    let text = text.trim().to_lowercase();
    if text.contains(['\n', '`', ';']) || text.matches('?').count() > 1 {
        return false;
    }
    text.len() <= 100 && ["hello", "hi", "what is ", "what are ", "define ", "who is ", "what does "]
        .iter().any(|prefix| if prefix.ends_with(' ') { text.starts_with(prefix) } else { text == *prefix })
        && !["code", "algorithm", "design", "prove", "implement", "complexity", "optimiz", "debug", "step by step", " my ", " your ", "resume", "résumé", "project", "experience", "sql query", "explain in detail"]
            .iter().any(|term| text.contains(term))
}

fn answer_instructions(
    model: &ModelInfo, parts: &[String], has_image: bool, code_only: bool,
) -> &'static str {
    let supports_short = model.provider == AnswerProvider::OpenRouter
        || (model.provider == AnswerProvider::Gemini && model.id == "gemini-3.1-flash-lite");
    if supports_short && !has_image && !code_only && simple_prompt(parts) {
        context::SHORT_ANSWER_INSTRUCTIONS
    } else {
        TRUSTED_ANSWER_INSTRUCTIONS
    }
}

async fn get_or_create_transport(
    app: &AppHandle,
    session_id: u64,
    provider: AnswerProvider,
    credential_revision: u64,
) -> Result<(Arc<AnswerTransport>, bool), AnswerErrorCode> {
    let (app_id, profile_key) = {
        let state = app.state::<AppState>();
        let state_ref = state.inner();
        let store = lock_store(state_ref);
        let Some(session) = store.active.as_ref() else {
            return Err(AnswerErrorCode::Internal);
        };
        if session.id != session_id
            || session.provider != provider
            || session.credential_revision != credential_revision
        {
            return Err(AnswerErrorCode::Internal);
        }
        if let Some(cached) = session
            .transports
            .get(&provider)
            .filter(|entry| entry.credential_revision == credential_revision)
        {
            return Ok((cached.transport.clone(), true));
        }
        (state_ref.app_id.clone(), session.profile_key.clone())
    };
    let service = provider.credential_service();
    let key_result = tauri::async_runtime::spawn_blocking(move || {
        vault::read_secret(&app_id, &profile_key, service)
    })
    .await;
    let api_key: Zeroizing<String> = match key_result {
        Ok(Ok(Some(key))) => key,
        Ok(Ok(None)) => return Err(AnswerErrorCode::MissingKey),
        Ok(Err(_)) | Err(_) => return Err(AnswerErrorCode::VaultError),
    };
    let client = answer::build_client().map_err(|_| AnswerErrorCode::Network)?;
    let state = app.state::<AppState>();
    let state_ref = state.inner();
    let mut store = lock_store(state_ref);
    let Some(session) = store.active.as_mut() else {
        return Err(AnswerErrorCode::Internal);
    };
    if session.id != session_id
        || session.provider != provider
        || session.credential_revision != credential_revision
    {
        return Err(AnswerErrorCode::Internal);
    }
    if let Some(existing) = session.transports.get(&provider).filter(|c| c.credential_revision == credential_revision) {
        return Ok((existing.transport.clone(), true));
    }
    let transport = Arc::new(AnswerTransport {
        provider,
        credential_revision,
        client,
        api_key,
    });
    session.transports.insert(
        provider,
        CachedTransport {
            credential_revision,
            transport: transport.clone(),
        },
    );
    Ok((transport, false))
}

fn update_attempt_delta(
    app: &AppHandle,
    session_id: u64,
    question_id: &str,
    attempt_id: &str,
    operation_id: u64,
    delta: &str,
) -> Option<u64> {
    let state = app.state::<AppState>();
    let mut store = lock_store(state.inner());
    let session = store.active.as_mut()?;
    if session.id != session_id {
        return None;
    }
    let matches_active = session
        .active_answer
        .as_ref()
        .map(|active| {
            active.question_id == question_id
                && active.attempt_id == attempt_id
                && active.operation_id == operation_id
        })
        .unwrap_or(false);
    if !matches_active {
        return None;
    }
    let question = session
        .questions
        .iter_mut()
        .rev()
        .find(|question| question.id == question_id)?;
    let attempt = question
        .attempts
        .iter_mut()
        .find(|attempt| attempt.id == attempt_id)?;
    if !attempt.status.is_active() {
        return None;
    }
    attempt.text.push_str(delta);
    let seq = attempt.delta_seq.wrapping_add(1).max(1);
    attempt.delta_seq = seq;
    if attempt.status == AttemptStatus::Starting {
        attempt.status = AttemptStatus::Streaming;
    }
    Some(seq)
}

fn fail_accepted_attempt(
    state: &AppState,
    session_id: u64,
    question_id: &str,
    attempt_id: &str,
    operation_id: u64,
) {
    let mut store = lock_store(state);
    let Some(session) = store.active.as_mut() else {
        return;
    };
    if session.id != session_id {
        return;
    }
    let matches_active = session
        .active_answer
        .as_ref()
        .map(|active| {
            active.question_id == question_id
                && active.attempt_id == attempt_id
                && active.operation_id == operation_id
        })
        .unwrap_or(false);
    if !matches_active {
        return;
    }
    let mut was_active = false;
    if let Some(attempt) = find_attempt_mut(session, question_id, attempt_id) {
        was_active = attempt.status.is_active();
        attempt.status = AttemptStatus::Stopped;
        attempt.error_code = Some(AnswerErrorCode::Stopped);
        attempt.message = Some(
            "The answer was stopped because the window connection was lost.".to_string(),
        );
    }
    if was_active {
        session.metrics.reliability.early_cancellations = session
            .metrics
            .reliability
            .early_cancellations
            .saturating_add(1);
    }
    session.active_answer = None;
    bump_revision(session);
}

struct AttemptRunMeasurements {
    dispatch_session_ms: Option<u64>,
    first_visible_received_session_ms: Option<u64>,
    first_code_line_received_session_ms: Option<u64>,
    first_closed_code_block_session_ms: Option<u64>,
    first_useful_received_session_ms: Option<u64>,
    first_useful_kind: Option<String>,
    unfinished_code_block: bool,
    terminal_session_ms: Option<u64>,
    connection_reused: Option<bool>,
}

fn finalize_attempt(
    app: &AppHandle,
    session_id: u64,
    question_id: &str,
    attempt_id: &str,
    operation_id: u64,
    outcome: StreamOutcome,
    send_failed: bool,
    measurements: AttemptRunMeasurements,
    sink: AnswerSink,
) {
    let status = match outcome.status {
        StreamStatus::Completed => AttemptStatus::Completed,
        StreamStatus::Stopped => AttemptStatus::Stopped,
        StreamStatus::Failed => AttemptStatus::Failed,
        StreamStatus::Incomplete => AttemptStatus::Incomplete,
    };
    let error_code = match status {
        AttemptStatus::Completed => None,
        _ => outcome.error_code.or(Some(AnswerErrorCode::Internal)),
    };
    let message = match status {
        AttemptStatus::Completed => None,
        AttemptStatus::Stopped => {
            if send_failed {
                Some(
                    "The answer was stopped because the window connection was lost."
                        .to_string(),
                )
            } else {
                Some(
                    "Stopped. Cancellation may arrive after the provider has begun processing; the partial answer is preserved."
                        .to_string(),
                )
            }
        }
        _ => outcome
            .error_message
            .clone()
            .or_else(|| error_code.map(|code| code.message().to_string())),
    };
    let retry_available_at_ms = if error_code == Some(AnswerErrorCode::RateLimited) {
        outcome
            .retry_after_secs
            .map(|seconds| now_epoch_ms().saturating_add(seconds.saturating_mul(1000)))
    } else {
        None
    };
    let status_text = match status {
        AttemptStatus::Completed => "completed",
        AttemptStatus::Stopped => "stopped",
        AttemptStatus::Failed => "failed",
        AttemptStatus::Incomplete => "incomplete",
        AttemptStatus::Starting | AttemptStatus::Streaming => "incomplete",
    };
    let unfinished_code_block = measurements.unfinished_code_block;
    let sample_status_text = if status == AttemptStatus::Completed && unfinished_code_block {
        "incomplete"
    } else {
        status_text
    };

    let state = app.state::<AppState>();
    let snapshot = {
        let mut store = lock_store(state.inner());
        let Some(session) = store.active.as_mut() else {
            return;
        };
        if session.id != session_id {
            return;
        }
        let matches_active = session
            .active_answer
            .as_ref()
            .map(|active| {
                active.question_id == question_id
                    && active.attempt_id == attempt_id
                    && active.operation_id == operation_id
            })
            .unwrap_or(false);
        if !matches_active {
            return;
        }
        let current_scope = metrics::scope_code(session.context_scope).to_string();
        let mut usage_record: Option<(String, String, String, Option<ProviderUsage>)> = None;
        let mut sample_record: Option<SampleInput> = None;
        let completed_valid = if let Some(question) = session
            .questions
            .iter_mut()
            .find(|question| question.id == question_id)
        {
            let topic_id = question.topic_id.clone();
            if let Some(attempt) = question
                .attempts
                .iter_mut()
                .find(|attempt| attempt.id == attempt_id)
            {
                attempt.status = status;
                attempt.text = outcome.text;
                attempt.error_code = error_code;
                attempt.message = message;
                attempt.retry_after_secs = outcome.retry_after_secs;
                attempt.retry_available_at_ms = retry_available_at_ms;
                let mut timing = attempt.timing.clone();
                timing.first_visible_text_ms = outcome.first_visible_text_ms;
                timing.first_code_line_ms = outcome.first_code_line_ms;
                timing.total_ms = Some(outcome.total_ms);
                timing.dispatch_at_session_ms = measurements.dispatch_session_ms;
                timing.first_visible_received_at_session_ms =
                    measurements.first_visible_received_session_ms;
                timing.first_code_line_received_at_session_ms =
                    measurements.first_code_line_received_session_ms;
                timing.first_closed_code_block_at_session_ms =
                    measurements.first_closed_code_block_session_ms;
                timing.first_useful_text_received_at_session_ms =
                    measurements.first_useful_received_session_ms;
                timing.first_useful_kind = measurements.first_useful_kind.clone();
                timing.unfinished_code_block = measurements.unfinished_code_block;
                timing.terminal_at_session_ms = measurements.terminal_session_ms;
                timing.connection_reused = measurements.connection_reused;
                attempt.timing = timing.clone();
                let reported_usage = outcome.usage.clone().filter(|entry| entry.has_any());
                attempt.usage = reported_usage.clone();
                let provider_id = attempt
                    .provider
                    .map(|provider| provider.id().to_string())
                    .unwrap_or_default();
                let model_id = attempt.model_id.clone().unwrap_or_default();
                let scope = timing
                    .scope_at_dispatch
                    .clone()
                    .unwrap_or_else(|| current_scope.clone());
                let input_type = timing
                    .input_type
                    .clone()
                    .unwrap_or_else(|| "text".to_string());
                let submission = if attempt.automatic { "automatic" } else { "manual" }.to_string();
                let queued = timing.queued || timing.queue_enter_at_session_ms.is_some();
                let connection = match timing.connection_reused {
                    Some(true) => "reused",
                    Some(false) => "first",
                    None => "unknown",
                }
                .to_string();
                let sample_timing = SampleTiming {
                    approved_at_ms: timing.approved_at_session_ms,
                    context_ready_ms: timing.context_ready_at_session_ms,
                    dispatch_ms: timing.dispatch_at_session_ms,
                    first_visible_received_ms: timing.first_visible_received_at_session_ms,
                    first_ui_render_ms: timing.first_ui_render_at_session_ms,
                    ui_render_uncertainty_ms: timing.ui_render_uncertainty_ms,
                    terminal_ms: timing.terminal_at_session_ms,
                    final_transcript_ms: timing.final_transcript_at_session_ms,
                    estimated_last_word_end_ms: timing.estimated_last_word_end_session_ms,
                    decision_start_ms: timing.decision_start_at_session_ms,
                    decision_ready_ms: timing.decision_ready_at_session_ms,
                    guard_end_ms: timing.guard_end_at_session_ms,
                    queue_enter_ms: timing.queue_enter_at_session_ms,
                    queue_exit_ms: timing.queue_exit_at_session_ms,
                    first_useful_received_ms: timing.first_useful_text_received_at_session_ms,
                    first_useful_kind: timing.first_useful_kind.clone(),
                    first_code_line_received_ms: timing.first_code_line_received_at_session_ms,
                    first_closed_code_block_received_ms: timing
                        .first_closed_code_block_at_session_ms,
                    unfinished_code_block: timing.unfinished_code_block,
                };
                let sample_context = SampleContext {
                    estimated_input_tokens: timing.estimated_input_tokens,
                    image_estimated_tokens: timing.image_estimated_tokens,
                    compact_context: timing.compact_context,
                    decision_requests: timing.decision_requests,
                    reused_early_result: timing.provisional_reused,
                    provider_usage_reported: reported_usage.is_some(),
                };
                sample_record = Some(SampleInput {
                    operation_id: Some(operation_id),
                    provider: provider_id.clone(),
                    model_id: model_id.clone(),
                    scope: scope.clone(),
                    input_type,
                    submission,
                    queued,
                    connection,
                    guard_ms: timing.guard_ms,
                    route: timing.route.clone(),
                    provisional_reused: Some(timing.provisional_reused),
                    status: sample_status_text.to_string(),
                    error_code: if unfinished_code_block && status == AttemptStatus::Completed {
                        Some("unfinished_code_block".to_string())
                    } else {
                        error_code.map(|code| code.as_str().to_string())
                    },
                    hold_kind: None,
                    timing: sample_timing,
                    context: sample_context,
                });
                if !provider_id.is_empty() {
                    usage_record = Some((provider_id, model_id, scope, reported_usage));
                }
                (
                    status == AttemptStatus::Completed
                        && attempt.origin == AttemptOrigin::Provider
                        && !attempt.context_changed,
                    topic_id,
                )
            } else {
                (false, topic_id)
            }
        } else {
            (false, String::new())
        };
        if session
            .active_answer
            .as_ref()
            .map(|active| active.attempt_id == attempt_id && active.operation_id == operation_id)
            .unwrap_or(false)
        {
            session.active_answer = None;
        }
        match status {
            AttemptStatus::Stopped => {
                session.metrics.reliability.early_cancellations = session
                    .metrics
                    .reliability
                    .early_cancellations
                    .saturating_add(1);
            }
            AttemptStatus::Incomplete => {
                session.metrics.reliability.incomplete_streams = session
                    .metrics
                    .reliability
                    .incomplete_streams
                    .saturating_add(1);
            }
            AttemptStatus::Completed if unfinished_code_block => {
                session.metrics.reliability.incomplete_streams = session
                    .metrics
                    .reliability
                    .incomplete_streams
                    .saturating_add(1);
            }
            _ => {}
        }
        if error_code == Some(AnswerErrorCode::Timeout) {
            session.metrics.reliability.timeouts = session
                .metrics
                .reliability
                .timeouts
                .saturating_add(1);
        }
        if let Some((service, model_id, scope, usage)) = usage_record {
            metrics::record_answer_operation(
                session,
                operation_id,
                service.as_str(),
                model_id.as_str(),
                scope.as_str(),
                usage.as_ref(),
            );
        }
        if let Some(sample_input) = sample_record {
            let _ = metrics::record_sample(session, sample_input);
        }
        let (is_valid_completion, topic_id) = completed_valid;
        if is_valid_completion {
            if let Some(problem) = session.topics.get_mut(&topic_id) {
                problem.last_completed_draft = Some(LinkedAttemptRef {
                    question_id: question_id.to_string(),
                    attempt_id: attempt_id.to_string(),
                });
            }
            bump_context_revision(session);
            context::refresh_cache(session);
        } else if status == AttemptStatus::Completed {
            clear_problem_draft_reference(session, question_id, attempt_id);
        }
        bump_revision(session);
        snapshot_of(session)
    };
    let _ = sink.send(AnswerChannelEvent::Done {
        session_id,
        snapshot,
    });
    automation::after_answer_finished(app, session_id);
    automation::dispatch_transcripts(app, session_id);
}

async fn run_answer_task(app: AppHandle, task: PendingAnswerTask) {
    let PendingAnswerTask {
        session_id,
        question_id,
        attempt_id,
        operation_id,
        provider,
        model,
        parts,
        prefer_low_latency,
        gemini_thinking,
        credential_revision,
        max_answer_bytes,
        cancel_rx,
        image,
        code_only,
        session_started_at,
        sink,
    } = task;

    let operation_started = Instant::now();
    let transport_result =
        get_or_create_transport(&app, session_id, provider, credential_revision).await;
    let mut send_failed = false;
    let (outcome, measurements) = match transport_result {
        Ok((transport, connection_reused)) => {
            let pre_stream_ms = operation_started.elapsed().as_millis() as u64;
            // Flash Lite took longer to start with explicit low thinking than
            // with its default. Respect an explicit user setting, never force it.
            let lower_gemini_thinking = provider == AnswerProvider::Gemini
                && gemini_thinking == GeminiThinkingSetting::Low
                && gemini_supports_lower_thinking(&model);
            let instructions = answer_instructions(&model, &parts, image.is_some(), code_only);
            let timeline = Arc::new(AnswerTimeline::new(session_started_at));
            let plan = AnswerPlan {
                provider,
                model,
                system_instruction: instructions.to_string(),
                parts,
                prefer_low_latency,
                lower_gemini_thinking,
                max_answer_bytes,
                image,
                code_only,
                timeline: Some(timeline.clone()),
            };
            let app_for_delta = app.clone();
            let delta_sink = sink.clone();
            let delta_question_id = question_id.clone();
            let delta_attempt_id = attempt_id.clone();
            let mut outcome_block = {
                let mut on_delta = |delta: &str| -> bool {
                    let Some(seq) = update_attempt_delta(
                        &app_for_delta,
                        session_id,
                        delta_question_id.as_str(),
                        delta_attempt_id.as_str(),
                        operation_id,
                        delta,
                    ) else {
                        send_failed = true;
                        return false;
                    };
                    let event = AnswerChannelEvent::Delta {
                        session_id,
                        question_id: delta_question_id.clone(),
                        attempt_id: delta_attempt_id.clone(),
                        operation_id,
                        seq,
                        delta: delta.to_string(),
                    };
                    if !delta_sink.send(event) {
                        send_failed = true;
                        return false;
                    }
                    true
                };
                answer::stream_answer(plan, transport, cancel_rx, &mut on_delta).await
            };
            let raw_first_visible = outcome_block.first_visible_text_ms;
            let raw_first_code_line = outcome_block.first_code_line_ms;
            let raw_first_useful = outcome_block.first_useful_text_ms;
            let raw_closed_block = outcome_block.first_closed_code_block_ms;
            let raw_total = outcome_block.total_ms;
            let dispatch_session_ms = timeline.dispatch_session_ms();
            let first_visible_received_session_ms = dispatch_session_ms.and_then(|dispatch| {
                raw_first_visible.map(|value| dispatch.saturating_add(value))
            });
            let first_code_line_received_session_ms = dispatch_session_ms.and_then(|dispatch| {
                raw_first_code_line.map(|value| dispatch.saturating_add(value))
            });
            let first_closed_code_block_session_ms = dispatch_session_ms.and_then(|dispatch| {
                raw_closed_block.map(|value| dispatch.saturating_add(value))
            });
            let first_useful_received_session_ms = dispatch_session_ms.and_then(|dispatch| {
                raw_first_useful.map(|value| dispatch.saturating_add(value))
            });
            let terminal_session_ms = dispatch_session_ms
                .map(|dispatch| dispatch.saturating_add(raw_total))
                .or_else(|| Some(session_started_at.elapsed().as_millis() as u64));
            let measurements = AttemptRunMeasurements {
                dispatch_session_ms,
                first_visible_received_session_ms,
                first_code_line_received_session_ms,
                first_closed_code_block_session_ms,
                first_useful_received_session_ms,
                first_useful_kind: outcome_block.first_useful_kind.clone(),
                unfinished_code_block: outcome_block.unfinished_code_block,
                terminal_session_ms,
                connection_reused: Some(connection_reused),
            };
            if pre_stream_ms > 0 {
                outcome_block.total_ms = outcome_block.total_ms.saturating_add(pre_stream_ms);
                outcome_block.first_visible_text_ms = outcome_block
                    .first_visible_text_ms
                    .map(|value| value.saturating_add(pre_stream_ms));
                outcome_block.first_code_line_ms = outcome_block
                    .first_code_line_ms
                    .map(|value| value.saturating_add(pre_stream_ms));
            }
            (outcome_block, measurements)
        }
        Err(code) => {
            let outcome = StreamOutcome {
                status: StreamStatus::Failed,
                text: String::new(),
                error_code: Some(code),
                error_message: Some(code.message().to_string()),
                retry_after_secs: None,
                first_visible_text_ms: None,
                first_code_line_ms: None,
                total_ms: operation_started.elapsed().as_millis() as u64,
                usage: None,
                first_useful_text_ms: None,
                first_useful_kind: None,
                first_closed_code_block_ms: None,
                unfinished_code_block: false,
            };
            let measurements = AttemptRunMeasurements {
                dispatch_session_ms: None,
                first_visible_received_session_ms: None,
                first_code_line_received_session_ms: None,
                first_closed_code_block_session_ms: None,
                first_useful_received_session_ms: None,
                first_useful_kind: None,
                unfinished_code_block: false,
                terminal_session_ms: Some(session_started_at.elapsed().as_millis() as u64),
                connection_reused: None,
            };
            (outcome, measurements)
        }
    };
    finalize_attempt(
        &app,
        session_id,
        question_id.as_str(),
        attempt_id.as_str(),
        operation_id,
        outcome,
        send_failed,
        measurements,
        sink,
    );
}

#[cfg(test)]
mod latency_tests {
    use super::*;
    #[test]
    fn short_instructions_are_limited_to_simple_prompts() {
        let simple = |text: &str| simple_prompt(&[format!("CURRENT_TASK\n{text}")]);
        assert!(simple("What is a queue?"));
        assert!(simple("Hello"));
        assert!(simple("What is the difference between a stack and a queue?"));
        assert!(!simple("What is my experience with Python?"));
        assert!(!simple("What is a queue? Can you write one?"));
        assert!(context::SHORT_ANSWER_INSTRUCTIONS.len() < TRUSTED_ANSWER_INSTRUCTIONS.len());
        assert!(!simple("What is the time complexity of this algorithm?"));
        assert!(!simple("Implement a queue"));
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod history_tests;
