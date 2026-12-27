export type Platform = "windows" | "macos" | "other";

export type ShortcutAction =
  | "decrease_alpha"
  | "increase_alpha"
  | "reset_alpha"
  | "toggle_collapsed"
  | "take_screenshot";

export interface ShortcutInfo {
  action: ShortcutAction;
  label: string;
  accelerator: string;
  display: string;
  keyCode: string;
  ctrl: boolean;
  meta: boolean;
  alt: boolean;
  shift: boolean;
  globalRegistered: boolean;
  error: string | null;
  isDefault: boolean;
}

export interface CaptureProtection {
  message: string;
  detail: string | null;
  excluded: boolean;
}

export interface WindowModeInfo {
  collapsed: boolean;
  alwaysOnTop: boolean;
  maximized: boolean;
}

export interface AppInfo {
  productName: string;
  platform: Platform;
  alpha: number;
  captureProtection: CaptureProtection;
  shortcuts: ShortcutInfo[];
  windowMode: WindowModeInfo;
}

export interface AlphaChanged {
  alpha: number;
}

export type CredentialService = "deepgram" | "openrouter" | "gemini";
export type AnswerProvider = "openrouter" | "gemini";
export type VisionCapability = "supported" | "unsupported" | "unknown";

export interface ModelInfo {
  provider: AnswerProvider;
  id: string;
  name: string;
  contextLength: number | null;
  maxOutputTokens: number | null;
  inputModalities: string[];
  outputModalities: string[];
  supportedOptions: string[];
  vision: VisionCapability;
}

export interface KeyStatuses {
  deepgram: boolean;
  openrouter: boolean;
  gemini: boolean;
}

export interface CredentialRevisions {
  deepgram: number;
  openrouter: number;
  gemini: number;
}

export interface ProfileSummary {
  displayName: string;
  profileKey: string;
}

export type InterviewType = "coding" | "technical" | "hr_behavioral" | "custom";
export type ContextScope = "interview_context" | "problem_only";
export type TranscriptionModel = "english" | "multilingual";

export interface TranscriptionLanguageConfig {
  model: TranscriptionModel;
  hints: string[];
}

export type DetectorMode = "local_only" | "hybrid" | "google_decisions";

export interface DetectorSettings {
  mode: DetectorMode;
  model: string;
  googleOptIn: boolean;
  shortPause: boolean;
}

export interface DetectionThresholds {
  intent: number;
  complete: number;
  reference: number;
}

export interface ReviewedDocumentSummary {
  summaryText: string;
  charCount: number;
  byteCount: number;
  tokenEstimate: number;
}

export interface ProjectSummary {
  id: string;
  name: string;
  dates: string | null;
  technologies: string[];
}

export interface ResumeIndexSummary {
  paragraphCount: number;
  employerCount: number;
  projectCount: number;
  roleCount: number;
  datesCount: number;
  technologyCount: number;
  responsibilityCount: number;
  resultCount: number;
  projects: ProjectSummary[];
}

export type ContextFitStatus = "fits" | "too_large" | "unknown" | "not_applicable";

export interface ContextFitSummary {
  status: ContextFitStatus;
  resumeTokens: number;
  jdTokens: number;
  combinedTokens: number;
  contextLength: number | null;
  responseAllowance: number;
  responseAllowanceFallback: boolean;
  safetyMargin: number;
  availableTokens: number | null;
  message: string;
}

export interface InterviewSnapshot {
  interviewType: InterviewType;
  language: string;
  transcription: TranscriptionLanguageConfig;
  detection: DetectorSettings;
  contextScope: ContextScope;
  resume: ReviewedDocumentSummary | null;
  jobDescription: ReviewedDocumentSummary | null;
  resumeIndex: ResumeIndexSummary | null;
  selectedProject: ProjectSummary | null;
  fit: ContextFitSummary;
}

export interface SetupSnapshot {
  profile: ProfileSummary | null;
  keys: KeyStatuses;
  manualChat: boolean;
  selectedProvider: AnswerProvider | null;
  selectedModel: ModelInfo | null;
  setupGeneration: number;
  credentialRevisions: CredentialRevisions;
  interview: InterviewSnapshot;
}

export type ExtractionErrorKind =
  | "unsupported"
  | "too_large"
  | "too_many_pages"
  | "timeout"
  | "encrypted"
  | "scanned"
  | "corrupt"
  | "empty"
  | "poorly_extracted";

export interface DocumentExtraction {
  fileType: string;
  pageCount: number | null;
  text: string;
}

export interface DocumentExtractionError {
  fileType: string;
  kind: ExtractionErrorKind;
  message: string;
}

export type UsernameCheckStatus =
  | "invalid"
  | "available"
  | "recognized"
  | "unavailable"
  | "storage_error";

export interface UsernameCheckResponse {
  status: UsernameCheckStatus;
  displayName: string | null;
  profileKey: string | null;
  message: string | null;
}

export type CatalogErrorCode =
  | "no_profile"
  | "missing_key"
  | "vault_error"
  | "bad_credentials"
  | "missing_access"
  | "rate_limited"
  | "timeout"
  | "network"
  | "provider_unavailable"
  | "request_rejected"
  | "invalid_response"
  | "request_failed";

export interface CatalogErrorInfo {
  code: CatalogErrorCode;
  message: string;
}

export interface CatalogResponse {
  provider: AnswerProvider;
  requestId: number;
  operationId: number;
  setupGeneration: number;
  credentialRevision: number;
  stale: boolean;
  fromCache: boolean;
  models: ModelInfo[];
  error: CatalogErrorInfo | null;
}

export type ResponseMode =
  | "auto"
  | "hint"
  | "approach"
  | "both_solutions"
  | "code_only";

export type GeminiThinkingSetting = "provider_default" | "low";

export type AttemptStatus =
  | "starting"
  | "streaming"
  | "completed"
  | "stopped"
  | "failed"
  | "incomplete";

export type AttemptOrigin = "provider" | "local_notice";
export type NoteSource = "typed" | "confirmed_suggestion";
export type LocalNoticeKind = "spoken_unknown";

export type AnswerErrorCode =
  | "missing_key"
  | "vault_error"
  | "bad_credentials"
  | "missing_access"
  | "payment_required"
  | "rate_limited"
  | "model_unavailable"
  | "timeout"
  | "network"
  | "provider_unavailable"
  | "request_rejected"
  | "invalid_response"
  | "blocked"
  | "output_limit"
  | "empty_response"
  | "interrupted"
  | "memory_limit"
  | "stopped"
  | "image_unsupported"
  | "internal";

export interface ContextSource {
  id: string;
  kind: string;
  label: string;
  exactText: string;
}

export interface AttemptTiming {
  requestStartedAtSessionMs: number | null;
  firstVisibleTextMs: number | null;
  firstCodeLineMs: number | null;
  totalMs: number | null;
  approvedAtSessionMs: number | null;
  contextReadyAtSessionMs: number | null;
  dispatchAtSessionMs: number | null;
  firstVisibleReceivedAtSessionMs: number | null;
  firstCodeLineReceivedAtSessionMs: number | null;
  firstClosedCodeBlockAtSessionMs: number | null;
  firstUiRenderAtSessionMs: number | null;
  uiRenderUncertaintyMs: number | null;
  terminalAtSessionMs: number | null;
  finalTranscriptAtSessionMs: number | null;
  estimatedLastWordEndSessionMs: number | null;
  decisionStartAtSessionMs: number | null;
  decisionReadyAtSessionMs: number | null;
  guardEndAtSessionMs: number | null;
  guardMs: number | null;
  queueEnterAtSessionMs: number | null;
  queueExitAtSessionMs: number | null;
  firstUsefulTextReceivedAtSessionMs: number | null;
  firstUsefulKind: string | null;
  compactContext: boolean;
  estimatedInputTokens: number;
  imageEstimatedTokens: number | null;
  decisionRequests: number;
  provisionalReused: boolean;
  route: string | null;
  connectionReused: boolean | null;
  unfinishedCodeBlock: boolean;
  inputType: string | null;
  queued: boolean;
  scopeAtDispatch: string | null;
}

export interface ProviderUsage {
  promptTokens: number | null;
  completionTokens: number | null;
  totalTokens: number | null;
  cachedTokens: number | null;
  reasoningTokens: number | null;
}

export interface ISaidNote {
  recordId: string;
  questionId: string;
  text: string;
  source: NoteSource;
  linkedAttemptId: string | null;
  identicalToSuggestion: boolean;
  revision: number;
}

export interface LinkedCodeSnippet {
  sourceQuestionId: string;
  sourceAttemptId: string;
  blockIndex: number;
  language: string | null;
  code: string;
}

export interface AnswerAttempt {
  id: string;
  sequence: number;
  status: AttemptStatus;
  text: string;
  deltaSeq: number;
  errorCode: AnswerErrorCode | null;
  message: string | null;
  retryAfterSecs: number | null;
  retryAvailableAtMs: number | null;
  contextChanged: boolean;
  origin: AttemptOrigin;
  responseMode: ResponseMode;
  languagePreference: string | null;
  provider: AnswerProvider | null;
  modelId: string | null;
  modelName: string | null;
  preferLowLatency: boolean;
  geminiThinking: GeminiThinkingSetting;
  sources: ContextSource[];
  timing: AttemptTiming;
  usage: ProviderUsage | null;
  automatic: boolean;
}

export interface ScreenshotMarker {
  width: number;
  height: number;
  mimeType: string;
}

export interface QuestionRecord {
  id: string;
  recordId: string;
  sequence: number;
  topicId: string;
  replyToIds: string[];
  text: string;
  languagePreference: string | null;
  responseMode: ResponseMode;
  linkedSnippet: LinkedCodeSnippet | null;
  note: ISaidNote | null;
  attempts: AnswerAttempt[];
  localNotice: LocalNoticeKind | null;
  withdrawn: boolean;
  screenshot: ScreenshotMarker | null;
  missedByUser: boolean;
}

export interface ProjectCorrection {
  id: string;
  projectId: string;
  projectName: string;
  text: string;
  originalPassage: string;
}

export interface TopicSummary {
  id: string;
  questionId: string;
  version: number;
  preview: string;
  selectedLanguage: string | null;
}

export interface GroundingConflict {
  projectId: string;
  projectName: string;
  resumeLabel: string;
  resumePassage: string;
  documentedTechnologies: string[];
  documentedTechnology: string;
  noteQuestionId: string;
  noteLabel: string;
  noteText: string;
  acknowledged: boolean;
  fingerprint: string;
  clarificationDraft: string;
}

export type GroundingPromptKind =
  | "reply_to"
  | "project_choice"
  | "technology_choice"
  | "ask_database"
  | "conflict"
  | "scope_choice";

export interface GroundingPrompt {
  kind: GroundingPromptKind;
  message: string;
  projectChoices: ProjectSummary[];
  technologyChoices: string[];
  projectId: string | null;
  noteQuestionId: string | null;
  conflict: GroundingConflict | null;
  topics: TopicSummary[];
}

export type SendStatus =
  | "accepted"
  | "needs_reply_to"
  | "needs_project_choice"
  | "needs_technology_choice"
  | "needs_database_clarification"
  | "needs_conflict_resolution"
  | "needs_scope_choice"
  | "memory_limit"
  | "drafted";

export interface SendQuestionOutcome {
  status: SendStatus;
  message: string | null;
  prompt: GroundingPrompt | null;
}

export interface MemoryUsage {
  usedBytes: number;
  warnBytes: number;
  limitBytes: number;
  warning: boolean;
  exceeded: boolean;
}

export type AudioSourceKind = "process" | "output_device";

export interface AudioSourceSummary {
  id: string;
  kind: AudioSourceKind;
  name: string;
  detail: string | null;
  isCallApp: boolean;
}

export interface AudioSourceCatalog {
  platform: Platform;
  processCaptureSupported: boolean;
  processCaptureReason: string | null;
  outputCaptureSupported: boolean;
  outputCaptureReason: string | null;
  apps: AudioSourceSummary[];
  devices: AudioSourceSummary[];
}

export type ListeningState =
  | "off"
  | "starting"
  | "listening"
  | "reconnecting"
  | "stopping"
  | "unavailable";

export type SpeechDraftOrigin = "final_turn" | "stopped" | "interrupted" | "gap";

export interface GlossarySuggestion {
  id: string;
  start: number;
  end: number;
  heard: string;
  alternatives: string[];
  reason: string;
}

export type HoldKind =
  | "manual"
  | "incomplete_timeout"
  | "low_confidence"
  | "detection_unavailable"
  | "prerequisite"
  | "unclear_reference"
  | "needs_screen"
  | "uncertain_intent"
  | "wording_check"
  | "grounding_prompt"
  | "constraint_after_dispatch"
  | "busy_queue"
  | "context_changed"
  | "queued_context_changed"
  | "gap"
  | "interrupted"
  | "local_review"
  | "withdrawn_started";

export interface QuestionReference {
  id: string;
  preview: string;
}

export interface SpeechDraft {
  id: string;
  text: string;
  origin: SpeechDraftOrigin;
  edited: boolean;
  held: boolean;
  gap: boolean;
  suggestions: GlossarySuggestion[];
  heldReason: string | null;
  holdKind: HoldKind | null;
  autoGenerated: boolean;
  referenceCandidates: QuestionReference[];
  mergeTargetQuestionId: string | null;
  mergePreview: string | null;
  detectedRoute: string | null;
}

export type AutomationStatus =
  | "listening_only"
  | "auto_send_local"
  | "auto_send_hybrid"
  | "auto_send_google"
  | "paused_for_review";

export interface QueuedAutomaticSnapshot {
  id: string;
  text: string;
  preview: string;
  reason: string;
}

export interface AutomationSnapshot {
  autoSend: boolean;
  canEnableAutoSend: boolean;
  status: AutomationStatus;
  mode: DetectorMode;
  detectorModel: string;
  googleOptIn: boolean;
  shortPause: boolean;
  googleKeyConfigured: boolean;
  thresholds: DetectionThresholds;
  pausedForReview: boolean;
  reviewCount: number;
  queued: QueuedAutomaticSnapshot | null;
  pendingSpeech: string[];
  detectedRoute: string | null;
  lastHoldReason: string | null;
  decisionInProgress: boolean;
  forceEndPending: boolean;
}

export interface LiveSpeechTurn {
  connectionGeneration: number;
  turnIndex: number;
  event: string;
  transcript: string;
}

export type ListeningErrorCode =
  | "missing_key"
  | "vault_error"
  | "bad_credentials"
  | "missing_access"
  | "payment_required"
  | "rate_limited"
  | "rejected"
  | "network"
  | "connection_timeout"
  | "provider_unavailable"
  | "invalid_response"
  | "retry_exhausted"
  | "capture_failed"
  | "permission_denied"
  | "unsupported"
  | "source_unavailable"
  | "source_changed"
  | "internal";

export interface ListeningErrorInfo {
  code: ListeningErrorCode;
  message: string;
  retryable: boolean;
  retryAfterMs: number | null;
}

export interface ListeningSnapshot {
  state: ListeningState;
  desired: boolean;
  sequence: number;
  connectionGeneration: number;
  audioLevel: number;
  source: AudioSourceSummary | null;
  selectedSourceId: string | null;
  error: ListeningErrorInfo | null;
  gap: boolean;
  deepgramConfigured: boolean;
  manualMode: boolean;
  liveTurn: LiveSpeechTurn | null;
  drafts: SpeechDraft[];
  automation: AutomationSnapshot;
}

export interface ListeningChangedPayload {
  sessionId: number;
  sessionRevision: number;
  listening: ListeningSnapshot;
}

export type ScreenSourceKind = "display" | "window";
export type ScreenPermissionState = "granted" | "not_required" | "prompt" | "denied";

export interface ScreenSource {
  id: string;
  kind: ScreenSourceKind;
  name: string;
  detail: string | null;
  width: number | null;
  height: number | null;
  isDefault: boolean;
}

export interface ScreenSourceCatalog {
  platform: Platform;
  supported: boolean;
  permission: ScreenPermissionState;
  reason: string | null;
  displays: ScreenSource[];
  windows: ScreenSource[];
  defaultDisplayId: string | null;
}

export interface ScreenshotPreviewInfo {
  revision: number;
  sourceName: string;
  sourceKind: ScreenSourceKind;
  mimeType: string;
  width: number;
  height: number;
  byteSize: number;
  estimatedImageTokens: number;
  preparationMs: number;
  visionCapability: VisionCapability;
  compatible: boolean;
  compatibilityMessage: string | null;
}

export interface ScreenshotBeginResponse {
  revision: number;
  snapshot: SessionSnapshot;
}

export interface ScreenshotCaptureResponse {
  revision: number;
  snapshot: SessionSnapshot;
  previewDataUrl: string;
}

export interface SessionClockSync {
  sessionMs: number;
}

export interface UsageRow {
  service: string;
  modelId: string;
  scope: string;
  callCount: number;
  reportedCount: number;
  missingUsageCount: number;
  promptTokens: number | null;
  completionTokens: number | null;
  totalTokens: number | null;
  cachedTokens: number | null;
  reasoningTokens: number | null;
  partial: boolean;
}

export interface SessionUsageSnapshot {
  rows: UsageRow[];
  deepgramStreamingMinutes: number;
}

export interface ReliabilityCounts {
  eligibleTurns: number;
  autoSends: number;
  heldDrafts: number;
  timeouts: number;
  earlyCancellations: number;
  corrections: number;
  duplicateAttemptsSuppressed: number;
  duplicateAnswers: number;
  userMarkedMissed: number;
  incompleteStreams: number;
  decisionRequests: number;
  reusedEarlyResults: number;
}

export interface SampleTiming {
  approvedAtMs: number | null;
  contextReadyMs: number | null;
  dispatchMs: number | null;
  firstVisibleReceivedMs: number | null;
  firstUiRenderMs: number | null;
  uiRenderUncertaintyMs: number | null;
  terminalMs: number | null;
  finalTranscriptMs: number | null;
  estimatedLastWordEndMs: number | null;
  decisionStartMs: number | null;
  decisionReadyMs: number | null;
  guardEndMs: number | null;
  queueEnterMs: number | null;
  queueExitMs: number | null;
  firstUsefulReceivedMs: number | null;
  firstUsefulKind: string | null;
  firstCodeLineReceivedMs: number | null;
  firstClosedCodeBlockReceivedMs: number | null;
  unfinishedCodeBlock: boolean;
}

export interface SampleContext {
  estimatedInputTokens: number;
  imageEstimatedTokens: number | null;
  compactContext: boolean;
  decisionRequests: number;
  reusedEarlyResult: boolean;
  providerUsageReported: boolean;
}

export interface TimingSample {
  seq: number;
  operationId: number | null;
  provider: string;
  modelId: string;
  scope: string;
  inputType: string;
  submission: string;
  queued: boolean;
  connection: string;
  guardMs: number | null;
  promptSizeBand: string;
  route: string | null;
  provisionalReused: boolean | null;
  status: string;
  errorCode: string | null;
  holdKind: string | null;
  timing: SampleTiming;
  context: SampleContext;
}

export interface TimingMetricSummary {
  key: string;
  count: number;
  medianMs: number | null;
  p95Ms: number | null;
  provisional: boolean;
}

export interface TimingGroup {
  provider: string;
  modelId: string;
  scope: string;
  inputType: string;
  submission: string;
  queued: boolean;
  connection: string;
  guardMs: number | null;
  provisionalReused: boolean | null;
  route: string | null;
  promptSizeBand: string;
  total: number;
  completed: number;
  stopped: number;
  failed: number;
  incomplete: number;
  held: number;
  timedOut: number;
  clarificationCount: number;
  solutionCount: number;
  metrics: TimingMetricSummary[];
}

export interface TimingSnapshot {
  samples: TimingSample[];
  groups: TimingGroup[];
  reliability: ReliabilityCounts;
}

export interface SessionSnapshot {
  sessionId: number;
  revision: number;
  setupGeneration: number;
  credentialRevision: number;
  profileDisplayName: string;
  provider: AnswerProvider;
  model: ModelInfo;
  interviewType: InterviewType;
  contextScope: ContextScope;
  spokenLanguage: string;
  codeLanguagePreference: string | null;
  responseOverride: ResponseMode;
  preferLowLatency: boolean;
  geminiThinking: GeminiThinkingSetting;
  geminiThinkingSupported: boolean;
  activeAttemptId: string | null;
  questions: QuestionRecord[];
  topics: TopicSummary[];
  activeTopicId: string | null;
  projects: ProjectSummary[];
  selectedProjectId: string | null;
  selectedProjectTechnology: string | null;
  corrections: ProjectCorrection[];
  groundingConflict: GroundingConflict | null;
  memory: MemoryUsage;
  automationHeld: boolean;
  listening: ListeningSnapshot;
  screenshot: ScreenshotPreviewInfo | null;
  usage: SessionUsageSnapshot;
  timing: TimingSnapshot;
}

export interface SessionReviewDocuments {
  resumeText: string;
  jobDescriptionText: string;
}

export interface ReplyTargetInput {
  newTopic: boolean;
  topicId: string | null;
}

export interface LinkedCodeRef {
  questionId: string;
  attemptId: string;
  blockIndex: number;
}

export type AnswerChannelEvent =
  | { type: "accepted"; snapshot: SessionSnapshot }
  | {
      type: "delta";
      sessionId: number;
      questionId: string;
      attemptId: string;
      operationId: number;
      seq: number;
      delta: string;
    }
  | { type: "done"; sessionId: number; snapshot: SessionSnapshot };
