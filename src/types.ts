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

export interface SetupSnapshot {
  profile: ProfileSummary | null;
  keys: KeyStatuses;
  manualChat: boolean;
  selectedProvider: AnswerProvider | null;
  selectedModel: ModelInfo | null;
  setupGeneration: number;
  credentialRevisions: CredentialRevisions;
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
