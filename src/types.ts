export type Platform = "windows" | "macos" | "other";

export type ShortcutAction =
  | "decrease_alpha"
  | "increase_alpha"
  | "reset_alpha"
  | "toggle_collapsed";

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

export interface ReviewedDocumentSummary {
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
