import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { CredentialField, maskAllSecrets } from "./CredentialField";
import type { CredentialFieldHandle } from "./CredentialField";
import { DocumentsStep } from "./DocumentsStep";
import { InterviewStep } from "./InterviewStep";
import { ModelsStep } from "./ModelsStep";
import { Welcome } from "./Welcome";
import type {
  AnswerProvider,
  ContextScope,
  CredentialService,
  DetectorSettings,
  DocumentExtraction,
  DocumentExtractionError,
  InterviewType,
  SessionSnapshot,
  SetupSnapshot,
  TranscriptionLanguageConfig,
  UsernameCheckResponse,
} from "../types";

type SetupStep =
  | "username"
  | "confirm"
  | "deepgram"
  | "provider"
  | "models"
  | "interview"
  | "documents"
  | "ready";

const MAX_UPLOAD_BYTES = 10 * 1024 * 1024;
const SUPPORTED_EXTENSIONS = new Set(["txt", "pdf", "docx"]);

function fileExtension(fileName: string): string {
  const dot = fileName.lastIndexOf(".");
  return dot >= 0 ? fileName.slice(dot + 1).toLowerCase() : "";
}

function fileTypeLabel(extension: string): string {
  switch (extension) {
    case "txt":
      return "TXT";
    case "pdf":
      return "PDF";
    case "docx":
      return "DOCX";
    default:
      return extension.trim().length > 0 ? extension.toUpperCase() : "File";
  }
}

function toExtractionError(error: unknown, fallbackFileType: string): DocumentExtractionError {
  if (
    typeof error === "object" &&
    error !== null &&
    "message" in error &&
    typeof (error as { message?: unknown }).message === "string"
  ) {
    const candidate = error as Partial<DocumentExtractionError>;
    return {
      fileType:
        typeof candidate.fileType === "string" && candidate.fileType.length > 0
          ? candidate.fileType
          : fallbackFileType,
      kind: typeof candidate.kind === "string" ? candidate.kind : "corrupt",
      message: candidate.message as string,
    };
  }
  return {
    fileType: fallbackFileType,
    kind: "corrupt",
    message:
      typeof error === "string" && error.trim().length > 0
        ? error
        : `The ${fallbackFileType} file could not be processed. Paste the text or choose a replacement file.`,
  };
}

function extractionErrorMessage(error: unknown, fallbackFileType: string): string {
  const failure = toExtractionError(error, fallbackFileType);
  const message =
    failure.message.trim().length > 0
      ? failure.message
      : `The ${failure.fileType} file could not be processed. Paste the text or choose a replacement file.`;
  if (message.toLowerCase().includes(failure.fileType.toLowerCase())) {
    return message;
  }
  return `${failure.fileType}: ${message}`;
}

async function extractLocalDocument(file: File): Promise<DocumentExtraction> {
  const extension = fileExtension(file.name);
  const label = fileTypeLabel(extension);
  if (!SUPPORTED_EXTENSIONS.has(extension)) {
    throw {
      fileType: label,
      kind: "unsupported",
      message: `${label} files are not supported here. Choose a TXT, PDF, or DOCX file, or paste the text.`,
    } satisfies DocumentExtractionError;
  }
  if (file.size > MAX_UPLOAD_BYTES) {
    throw {
      fileType: label,
      kind: "too_large",
      message: `The ${label} file is larger than 10 MB. Paste the text or choose a replacement file.`,
    } satisfies DocumentExtractionError;
  }
  const bytes = new Uint8Array(await file.arrayBuffer());
  try {
    return await invoke<DocumentExtraction>("extract_document", bytes, {
      headers: { "x-document-extension": extension },
    });
  } catch (error) {
    throw toExtractionError(error, label);
  }
}

function formatCount(value: number): string {
  return value.toLocaleString();
}

function interviewTypeLabel(type: InterviewType): string {
  switch (type) {
    case "coding":
      return "Coding";
    case "technical":
      return "Technical";
    case "hr_behavioral":
      return "HR/Behavioral";
    default:
      return "Custom";
  }
}

function scopeLabel(scope: ContextScope): string {
  return scope === "problem_only" ? "Problem only" : "Interview context";
}

interface PendingNewProfile {
  username: string;
  displayName: string;
}

interface SetupFlowProps {
  focusSignal: number;
  onSessionStarted: (snapshot: SessionSnapshot) => void;
}

function errorText(error: unknown, fallback: string): string {
  if (typeof error === "string" && error.trim().length > 0) {
    return error;
  }
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  return fallback;
}

function providerLabel(provider: AnswerProvider): string {
  return provider === "openrouter" ? "OpenRouter" : "Google Gemini";
}

function visionLabel(vision: "supported" | "unsupported" | "unknown"): string {
  switch (vision) {
    case "supported":
      return "Vision supported";
    case "unsupported":
      return "Vision not supported";
    default:
      return "Vision unknown";
  }
}

export function SetupFlow({ focusSignal, onSessionStarted }: SetupFlowProps) {
  const [step, setStep] = useState<SetupStep>("username");
  const [history, setHistory] = useState<SetupStep[]>([]);
  const [snapshot, setSnapshot] = useState<SetupSnapshot | null>(null);
  const snapshotRef = useRef<SetupSnapshot | null>(null);

  const [username, setUsername] = useState("");
  const [usernameError, setUsernameError] = useState<string | null>(null);
  const [usernameSubmitting, setUsernameSubmitting] = useState(false);
  const [pendingNewProfile, setPendingNewProfile] = useState<PendingNewProfile | null>(null);
  const [confirmError, setConfirmError] = useState<string | null>(null);
  const [confirmSubmitting, setConfirmSubmitting] = useState(false);
  const stepRef = useRef<SetupStep>("username");
  stepRef.current = step;

  const [providerChoice, setProviderChoice] = useState<AnswerProvider>("openrouter");
  const [deepgramEditing, setDeepgramEditing] = useState(false);
  const [answerEditing, setAnswerEditing] = useState(false);
  const [fieldBusy, setFieldBusy] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [deepgramActionError, setDeepgramActionError] = useState<string | null>(null);
  const [providerActionError, setProviderActionError] = useState<string | null>(null);

  const [interviewType, setInterviewType] = useState<InterviewType>("coding");
  const [contextScope, setContextScope] = useState<ContextScope>("interview_context");
  const [transcriptionLanguage, setTranscriptionLanguage] =
    useState<TranscriptionLanguageConfig>({ model: "english", hints: [] });
  const [detection, setDetection] = useState<DetectorSettings>({
    mode: "local_only",
    model: "gemini-decision-1",
    googleOptIn: false,
    shortPause: false,
  });
  const [resumeText, setResumeText] = useState("");
  const [jobDescriptionText, setJobDescriptionText] = useState("");
  const [resumeSourceLabel, setResumeSourceLabel] = useState<string | null>(null);
  const [jdSourceLabel, setJdSourceLabel] = useState<string | null>(null);
  const [resumeError, setResumeError] = useState<string | null>(null);
  const [jdError, setJdError] = useState<string | null>(null);
  const [resumeExtracting, setResumeExtracting] = useState(false);
  const [jdExtracting, setJdExtracting] = useState(false);
  const [resumeReviewed, setResumeReviewed] = useState(false);
  const [jdReviewed, setJdReviewed] = useState(false);
  const [interviewActionError, setInterviewActionError] = useState<string | null>(null);
  const [documentsActionError, setDocumentsActionError] = useState<string | null>(null);
  const [startBusy, setStartBusy] = useState(false);
  const [startError, setStartError] = useState<string | null>(null);

  const modelsReturnTargetRef = useRef<"interview" | "ready">("interview");
  const resumeExtractionSeqRef = useRef(0);
  const jdExtractionSeqRef = useRef(0);
  const pinnedResumeTextRef = useRef<string | null>(null);
  const pinnedJdTextRef = useRef<string | null>(null);
  const mountedRef = useRef(true);
  const usernameSeqRef = useRef(0);
  const usernameInFlightRef = useRef(false);
  const activationSeqRef = useRef(0);
  const activationInFlightRef = useRef(false);
  const usernameInputRef = useRef<HTMLInputElement>(null);
  const confirmContinueRef = useRef<HTMLButtonElement>(null);
  const deepgramRef = useRef<CredentialFieldHandle>(null);
  const providerRef = useRef<CredentialFieldHandle>(null);
  const detectionGeminiRef = useRef<CredentialFieldHandle>(null);
  const readyHeadingRef = useRef<HTMLHeadingElement>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const applySnapshot = (next: SetupSnapshot) => {
    snapshotRef.current = next;
    setSnapshot(next);
  };

  const clearStepMessages = () => {
    setFieldBusy(false);
    setActionBusy(false);
    setDeepgramActionError(null);
    setProviderActionError(null);
    setInterviewActionError(null);
    setDocumentsActionError(null);
    setResumeError(null);
    setJdError(null);
    setStartError(null);
  };

  const resetInterviewDrafts = () => {
    setInterviewType("coding");
    setContextScope("interview_context");
    setTranscriptionLanguage({ model: "english", hints: [] });
    setDetection({
      mode: "local_only",
      model: "gemini-decision-1",
      googleOptIn: false,
      shortPause: false,
    });
    setResumeText("");
    setJobDescriptionText("");
    setResumeSourceLabel(null);
    setJdSourceLabel(null);
    setResumeError(null);
    setJdError(null);
    setResumeExtracting(false);
    setJdExtracting(false);
    setResumeReviewed(false);
    setJdReviewed(false);
    setInterviewActionError(null);
    setDocumentsActionError(null);
    resumeExtractionSeqRef.current += 1;
    jdExtractionSeqRef.current += 1;
    pinnedResumeTextRef.current = null;
    pinnedJdTextRef.current = null;
  };

  const navigate = (next: SetupStep) => {
    maskAllSecrets();
    clearStepMessages();
    setHistory((previous) => [...previous, step]);
    setStep(next);
  };

  const goBack = () => {
    if (history.length === 0) {
      return;
    }
    const previous = history[history.length - 1];
    maskAllSecrets();
    clearStepMessages();
    setHistory(history.slice(0, -1));
    setStep(previous);
  };

  const enterDeepgram = () => {
    maskAllSecrets();
    clearStepMessages();
    resetInterviewDrafts();
    setProviderActionError(null);
    setDeepgramEditing(false);
    setAnswerEditing(false);
    setHistory(["username"]);
    setStep("deepgram");
  };

  useEffect(() => {
    if (step === "provider" && snapshot?.selectedProvider) {
      setProviderChoice(snapshot.selectedProvider);
    }
  }, [step, snapshot?.selectedProvider]);

  useEffect(() => {
    if (step === "interview" && snapshot) {
      setInterviewType(snapshot.interview.interviewType);
      setContextScope(snapshot.interview.contextScope);
      setTranscriptionLanguage(
        snapshot.interview.transcription ?? { model: "english", hints: [] },
      );
      setDetection(
        snapshot.interview.detection ?? {
          mode: "local_only",
          model: "gemini-decision-1",
          googleOptIn: false,
          shortPause: false,
        },
      );
    }
  }, [step, snapshot?.setupGeneration]);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      switch (step) {
        case "username":
          usernameInputRef.current?.focus();
          break;
        case "confirm":
          confirmContinueRef.current?.focus();
          break;
        case "deepgram":
          deepgramRef.current?.focus();
          break;
        case "provider":
          providerRef.current?.focus();
          break;
        case "models":
          document.getElementById("model-search")?.focus();
          break;
        case "interview":
          document.getElementById("interview-title")?.focus();
          break;
        case "documents":
          document.getElementById("documents-title")?.focus();
          break;
        case "ready":
          readyHeadingRef.current?.focus();
          break;
      }
    }, 0);
    return () => window.clearTimeout(timer);
  }, [step, focusSignal]);

  const handleUsernameSubmit = async () => {
    if (usernameSubmitting || usernameInFlightRef.current) {
      return;
    }
    const seq = usernameSeqRef.current + 1;
    usernameSeqRef.current = seq;
    usernameInFlightRef.current = true;
    const isCurrent = () => mountedRef.current && usernameSeqRef.current === seq;
    setUsernameSubmitting(true);
    setUsernameError(null);
    try {
      const response = await invoke<UsernameCheckResponse>("check_username", { username });
      if (!isCurrent()) {
        return;
      }
      if (response.status === "available") {
        setPendingNewProfile({
          username,
          displayName: response.displayName ?? username.trim(),
        });
        setConfirmError(null);
        navigate("confirm");
        return;
      }
      if (response.status === "recognized") {
        const next = await invoke<SetupSnapshot>("activate_profile", {
          username,
          createNew: false,
        });
        if (!isCurrent()) {
          return;
        }
        applySnapshot(next);
        setPendingNewProfile(null);
        setProviderChoice(next.selectedProvider ?? "openrouter");
        enterDeepgram();
        return;
      }
      setUsernameError(
        response.message ??
          (response.status === "unavailable"
            ? "Username unavailable"
            : "The username could not be checked."),
      );
    } catch (error) {
      if (isCurrent()) {
        setUsernameError(errorText(error, "The username could not be checked."));
      }
    } finally {
      usernameInFlightRef.current = false;
      if (mountedRef.current && usernameSeqRef.current === seq) {
        setUsernameSubmitting(false);
      }
    }
  };

  const handleConfirmSubmit = async () => {
    if (confirmSubmitting || activationInFlightRef.current || !pendingNewProfile) {
      return;
    }
    const seq = activationSeqRef.current + 1;
    activationSeqRef.current = seq;
    activationInFlightRef.current = true;
    const isCurrent = () => mountedRef.current && activationSeqRef.current === seq;
    setConfirmSubmitting(true);
    setConfirmError(null);
    try {
      const next = await invoke<SetupSnapshot>("activate_profile", {
        username: pendingNewProfile.username,
        createNew: true,
      });
      if (!isCurrent()) {
        return;
      }
      applySnapshot(next);
      setPendingNewProfile(null);
      setProviderChoice(next.selectedProvider ?? "openrouter");
      enterDeepgram();
    } catch (error) {
      if (isCurrent()) {
        setConfirmError(errorText(error, "The profile could not be created."));
      }
    } finally {
      activationInFlightRef.current = false;
      if (mountedRef.current && activationSeqRef.current === seq) {
        setConfirmSubmitting(false);
      }
    }
  };

  const handleSaveCredential = async (service: CredentialService, secret: string) => {
    const current = snapshotRef.current;
    if (!current?.profile) {
      throw "Select a profile first.";
    }
    const generation = current.setupGeneration;
    const next = await invoke<SetupSnapshot>("save_credential", { service, secret });
    if (snapshotRef.current?.setupGeneration !== generation) {
      throw "The profile changed before the key operation completed.";
    }
    applySnapshot(next);
  };

  const handleRemoveCredential = async (service: CredentialService) => {
    const current = snapshotRef.current;
    if (!current?.profile) {
      throw "Select a profile first.";
    }
    const generation = current.setupGeneration;
    const next = await invoke<SetupSnapshot>("remove_credential", { service });
    if (snapshotRef.current?.setupGeneration !== generation) {
      throw "The profile changed before the key operation completed.";
    }
    applySnapshot(next);
  };

  const handleRevealCredential = async (service: CredentialService): Promise<string> => {
    const current = snapshotRef.current;
    if (!current?.profile) {
      throw "Select a profile first.";
    }
    const generation = current.setupGeneration;
    const secret = await invoke<string>("reveal_credential", { service });
    if (snapshotRef.current?.setupGeneration !== generation) {
      throw "The profile changed before the key could be revealed.";
    }
    return secret;
  };

  const handleDeepgramContinue = async () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    const field = deepgramRef.current;
    if (!field) {
      return;
    }
    setDeepgramActionError(null);
    const editingFromReady = history.length > 0 && history[history.length - 1] === "ready";
    const ok = await field.flush();
    if (!ok) {
      return;
    }
    const current = snapshotRef.current;
    if (!current?.profile) {
      setDeepgramActionError("Select a profile first.");
      return;
    }
    setActionBusy(true);
    try {
      const next = await invoke<SetupSnapshot>("set_manual_chat", { manualChat: false });
      if (!mountedRef.current) {
        return;
      }
      if (snapshotRef.current?.setupGeneration !== current.setupGeneration) {
        return;
      }
      applySnapshot(next);
    } catch (error) {
      if (mountedRef.current) {
        setDeepgramActionError(errorText(error, "The setup state could not be updated."));
      }
      return;
    } finally {
      if (mountedRef.current) {
        setActionBusy(false);
      }
    }
    if (!mountedRef.current) {
      return;
    }
    setDeepgramEditing(false);
    if (editingFromReady) {
      maskAllSecrets();
      clearStepMessages();
      setHistory(history.slice(0, -1));
      setStep("ready");
    } else {
      navigate("provider");
    }
  };

  const handleDeepgramSkip = async () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    const current = snapshotRef.current;
    if (!current?.profile) {
      setDeepgramActionError("Select a profile first.");
      return;
    }
    setDeepgramActionError(null);
    const editingFromReady = history.length > 0 && history[history.length - 1] === "ready";
    maskAllSecrets();
    setActionBusy(true);
    try {
      const next = await invoke<SetupSnapshot>("set_manual_chat", { manualChat: true });
      if (!mountedRef.current) {
        return;
      }
      if (snapshotRef.current?.setupGeneration !== current.setupGeneration) {
        return;
      }
      applySnapshot(next);
    } catch (error) {
      if (mountedRef.current) {
        setDeepgramActionError(errorText(error, "The setup state could not be updated."));
      }
      return;
    } finally {
      if (mountedRef.current) {
        setActionBusy(false);
      }
    }
    if (!mountedRef.current) {
      return;
    }
    setDeepgramEditing(false);
    if (editingFromReady) {
      clearStepMessages();
      setHistory(history.slice(0, -1));
      setStep("ready");
    } else {
      navigate("provider");
    }
  };

  const handleDeepgramBack = () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    setDeepgramEditing(false);
    goBack();
  };

  const handleProviderChange = (next: AnswerProvider) => {
    if (fieldBusy || actionBusy || next === providerChoice) {
      return;
    }
    maskAllSecrets();
    setProviderActionError(null);
    setProviderChoice(next);
  };

  const handleProviderContinue = async () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    const field = providerRef.current;
    if (!field) {
      return;
    }
    setProviderActionError(null);
    const ok = await field.flush();
    if (!ok) {
      return;
    }
    const current = snapshotRef.current;
    if (!current?.profile) {
      setProviderActionError("Select a profile first.");
      return;
    }
    if (!current.keys[providerChoice]) {
      setProviderActionError("Save a key for this provider before continuing.");
      return;
    }
    const generation = current.setupGeneration;
    setActionBusy(true);
    try {
      const next = await invoke<SetupSnapshot>("select_provider", {
        provider: providerChoice,
      });
      if (!mountedRef.current) {
        return;
      }
      if (snapshotRef.current?.setupGeneration !== generation) {
        return;
      }
      applySnapshot(next);
    } catch (error) {
      if (mountedRef.current) {
        setProviderActionError(errorText(error, "The provider could not be selected."));
      }
      return;
    } finally {
      if (mountedRef.current) {
        setActionBusy(false);
      }
    }
    if (!mountedRef.current) {
      return;
    }
    setAnswerEditing(false);
    modelsReturnTargetRef.current = history.includes("ready") ? "ready" : "interview";
    navigate("models");
  };

  const handleProviderBack = () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    setAnswerEditing(false);
    goBack();
  };

  const handleModelsEditKey = () => {
    maskAllSecrets();
    clearStepMessages();
    setAnswerEditing(true);
    navigate("provider");
  };

  const finishModels = () => {
    maskAllSecrets();
    clearStepMessages();
    const target = modelsReturnTargetRef.current;
    modelsReturnTargetRef.current = "interview";
    if (target === "ready") {
      const readyIndex = history.lastIndexOf("ready");
      if (readyIndex >= 0) {
        setHistory(history.slice(0, readyIndex));
      } else {
        setHistory([...history, "models"]);
      }
      setStep("ready");
    } else {
      navigate("interview");
    }
  };

  const handleModelsReady = async (modelId: string): Promise<string | null> => {
    const current = snapshotRef.current;
    if (!current?.profile) {
      return "Select a profile first.";
    }
    const provider = current.selectedProvider;
    if (!provider) {
      return "Select a provider first.";
    }
    const generation = current.setupGeneration;
    try {
      const next = await invoke<SetupSnapshot>("select_model", { provider, modelId });
      if (!mountedRef.current) {
        return null;
      }
      if (snapshotRef.current?.setupGeneration !== generation) {
        return "The profile changed before the model was selected.";
      }
      applySnapshot(next);
      if (stepRef.current !== "models") {
        return null;
      }
    } catch (error) {
      return errorText(error, "The model could not be selected.");
    }
    finishModels();
    return null;
  };

  const handleReadyEditDeepgram = () => {
    if (fieldBusy) {
      return;
    }
    maskAllSecrets();
    clearStepMessages();
    setDeepgramEditing(true);
    setAnswerEditing(false);
    setHistory([...history, "ready"]);
    setStep("deepgram");
  };

  const handleReadyEditAnswerKey = () => {
    if (fieldBusy) {
      return;
    }
    maskAllSecrets();
    clearStepMessages();
    setDeepgramEditing(false);
    setAnswerEditing(true);
    setHistory([...history, "ready"]);
    setStep("provider");
  };

  const handleReadyChangeModel = () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    maskAllSecrets();
    clearStepMessages();
    setAnswerEditing(false);
    const current = snapshotRef.current;
    const provider = current?.selectedProvider ?? null;
    modelsReturnTargetRef.current = "ready";
    setHistory([...history, "ready"]);
    if (current && provider && current.keys[provider]) {
      setStep("models");
    } else {
      setAnswerEditing(true);
      setStep("provider");
    }
  };

  const handleInterviewBack = () => {
    if (actionBusy) {
      return;
    }
    setInterviewActionError(null);
    goBack();
  };

  const handleInterviewContinue = async () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    const current = snapshotRef.current;
    if (!current?.profile) {
      setInterviewActionError("Select a profile first.");
      return;
    }
    if (detection.mode !== "local_only" && detection.googleOptIn) {
      const keyField = detectionGeminiRef.current;
      if (keyField) {
        const flushed = await keyField.flush();
        if (!flushed) {
          setInterviewActionError(
            "Save or clear the Gemini key field before continuing.",
          );
          return;
        }
      }
    }
    const latestSnapshot = snapshotRef.current;
    if (!latestSnapshot?.profile) {
      setInterviewActionError("Select a profile first.");
      return;
    }
    if (detection.mode !== "local_only" && detection.googleOptIn && !latestSnapshot.keys.gemini) {
      setInterviewActionError(
        "Save a Gemini key before opting in to Google Decisions.",
      );
      return;
    }
    if (detection.mode !== "local_only" && !detection.googleOptIn) {
      setInterviewActionError(
        "Explicitly opt in to Google Decisions before selecting Hybrid or Google Decisions.",
      );
      return;
    }
    const generation = latestSnapshot.setupGeneration;
    const previousScope = latestSnapshot.interview.contextScope;
    const widening =
      previousScope === "problem_only" && contextScope === "interview_context";
    setInterviewActionError(null);
    setActionBusy(true);
    let next: SetupSnapshot | null = null;
    try {
      next = await invoke<SetupSnapshot>("set_interview_settings", {
        interviewType,
        contextScope,
        transcriptionLanguage,
        detection,
      });
      if (!mountedRef.current) {
        return;
      }
      if (snapshotRef.current?.setupGeneration !== generation) {
        return;
      }
      applySnapshot(next);
    } catch (error) {
      if (mountedRef.current) {
        setInterviewActionError(errorText(error, "Interview setup could not be saved."));
      }
      return;
    } finally {
      if (mountedRef.current) {
        setActionBusy(false);
      }
    }
    if (!mountedRef.current || !next) {
      return;
    }
    const hasPinnedDocuments = Boolean(
      next.interview.resume && next.interview.jobDescription,
    );
    if (!hasPinnedDocuments) {
      navigate("documents");
      return;
    }
    if (widening) {
      setResumeReviewed(false);
      setJdReviewed(false);
      navigate("documents");
      return;
    }
    const readyIndex = history.lastIndexOf("ready");
    maskAllSecrets();
    clearStepMessages();
    if (readyIndex >= 0) {
      setHistory(history.slice(0, readyIndex));
    } else {
      setHistory([...history, "interview"]);
    }
    setStep("ready");
  };

  const handleResumeTextChange = (value: string) => {
    setResumeText(value);
    setResumeSourceLabel(null);
    setResumeReviewed(false);
    setResumeError(null);
  };

  const handleJdTextChange = (value: string) => {
    setJobDescriptionText(value);
    setJdSourceLabel(null);
    setJdReviewed(false);
    setJdError(null);
  };

  const handleResumeFile = async (file: File) => {
    if (resumeExtracting || actionBusy) {
      return;
    }
    const sequence = resumeExtractionSeqRef.current + 1;
    resumeExtractionSeqRef.current = sequence;
    setResumeExtracting(true);
    setResumeError(null);
    const fallbackType = fileTypeLabel(fileExtension(file.name));
    try {
      const extraction = await extractLocalDocument(file);
      if (
        !mountedRef.current ||
        resumeExtractionSeqRef.current !== sequence
      ) {
        return;
      }
      setResumeText(extraction.text);
      setResumeReviewed(false);
      const pages =
        extraction.pageCount !== null
          ? ` (${extraction.pageCount} ${extraction.pageCount === 1 ? "page" : "pages"})`
          : "";
      setResumeSourceLabel(`Extracted from ${extraction.fileType}${pages}: ${file.name}`);
    } catch (error) {
      if (
        !mountedRef.current ||
        resumeExtractionSeqRef.current !== sequence
      ) {
        return;
      }
      setResumeError(extractionErrorMessage(error, fallbackType));
    } finally {
      if (
        mountedRef.current &&
        resumeExtractionSeqRef.current === sequence
      ) {
        setResumeExtracting(false);
      }
    }
  };

  const handleJdFile = async (file: File) => {
    if (jdExtracting || actionBusy) {
      return;
    }
    const sequence = jdExtractionSeqRef.current + 1;
    jdExtractionSeqRef.current = sequence;
    setJdExtracting(true);
    setJdError(null);
    const fallbackType = fileTypeLabel(fileExtension(file.name));
    try {
      const extraction = await extractLocalDocument(file);
      if (!mountedRef.current || jdExtractionSeqRef.current !== sequence) {
        return;
      }
      setJobDescriptionText(extraction.text);
      setJdReviewed(false);
      const pages =
        extraction.pageCount !== null
          ? ` (${extraction.pageCount} ${extraction.pageCount === 1 ? "page" : "pages"})`
          : "";
      setJdSourceLabel(`Extracted from ${extraction.fileType}${pages}: ${file.name}`);
    } catch (error) {
      if (!mountedRef.current || jdExtractionSeqRef.current !== sequence) {
        return;
      }
      setJdError(extractionErrorMessage(error, fallbackType));
    } finally {
      if (mountedRef.current && jdExtractionSeqRef.current === sequence) {
        setJdExtracting(false);
      }
    }
  };

  const handleDocumentsBack = () => {
    if (actionBusy || resumeExtracting || jdExtracting) {
      return;
    }
    setDocumentsActionError(null);
    goBack();
  };

  const handleDocumentsContinue = async () => {
    if (fieldBusy || actionBusy || resumeExtracting || jdExtracting) {
      return;
    }
    if (!resumeText.trim() || !jobDescriptionText.trim()) {
      setDocumentsActionError("Provide and review both the résumé and job description.");
      return;
    }
    if (!resumeReviewed || !jdReviewed) {
      setDocumentsActionError("Confirm that you reviewed both texts before continuing.");
      return;
    }
    const current = snapshotRef.current;
    if (!current?.profile) {
      setDocumentsActionError("Select a profile first.");
      return;
    }
    const generation = current.setupGeneration;
    setDocumentsActionError(null);
    setActionBusy(true);
    let next: SetupSnapshot | null = null;
    try {
      next = await invoke<SetupSnapshot>("review_documents", {
        resumeText,
        jobDescriptionText,
      });
      if (!mountedRef.current) {
        return;
      }
      if (snapshotRef.current?.setupGeneration !== generation) {
        return;
      }
      applySnapshot(next);
    } catch (error) {
      if (mountedRef.current) {
        setDocumentsActionError(errorText(error, "The reviewed texts could not be saved."));
      }
      return;
    } finally {
      if (mountedRef.current) {
        setActionBusy(false);
      }
    }
    if (!mountedRef.current || !next) {
      return;
    }
    pinnedResumeTextRef.current = resumeText;
    pinnedJdTextRef.current = jobDescriptionText;
    const readyIndex = history.lastIndexOf("ready");
    maskAllSecrets();
    clearStepMessages();
    if (readyIndex >= 0) {
      setHistory(history.slice(0, readyIndex));
    } else {
      setHistory([...history, "documents"]);
    }
    setStep("ready");
  };

  const handleReadyEditInterview = () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    maskAllSecrets();
    clearStepMessages();
    setAnswerEditing(false);
    setDeepgramEditing(false);
    const current = snapshotRef.current;
    setInterviewType(current?.interview.interviewType ?? "coding");
    setContextScope(current?.interview.contextScope ?? "interview_context");
    setTranscriptionLanguage(
      current?.interview.transcription ?? { model: "english", hints: [] },
    );
    setDetection(
      current?.interview.detection ?? {
        mode: "local_only",
        model: "gemini-decision-1",
        googleOptIn: false,
        shortPause: false,
      },
    );
    setHistory([...history, "ready"]);
    setStep("interview");
  };

  const handleReadyEditDocuments = () => {
    if (fieldBusy || actionBusy) {
      return;
    }
    maskAllSecrets();
    clearStepMessages();
    setAnswerEditing(false);
    setDeepgramEditing(false);
    const current = snapshotRef.current;
    setResumeReviewed(
      Boolean(current?.interview.resume) &&
        pinnedResumeTextRef.current === resumeText &&
        resumeText.trim().length > 0,
    );
    setJdReviewed(
      Boolean(current?.interview.jobDescription) &&
        pinnedJdTextRef.current === jobDescriptionText &&
        jobDescriptionText.trim().length > 0,
    );
    setHistory([...history, "ready"]);
    setStep("documents");
  };

  const handleStartSession = async () => {
    if (startBusy) {
      return;
    }
    const current = snapshotRef.current;
    if (!current?.profile) {
      setStartError("Select a profile first.");
      return;
    }
    if (!current.selectedProvider || !current.selectedModel) {
      setStartError("Choose a provider and model before starting.");
      return;
    }
    const generation = current.setupGeneration;
    setStartError(null);
    setStartBusy(true);
    try {
      const next = await invoke<SessionSnapshot>("start_session");
      if (!mountedRef.current) {
        return;
      }
      if (snapshotRef.current?.setupGeneration !== generation) {
        return;
      }
      onSessionStarted(next);
    } catch (error) {
      if (mountedRef.current) {
        setStartError(errorText(error, "The session could not be started."));
      }
    } finally {
      if (mountedRef.current) {
        setStartBusy(false);
      }
    }
  };

  const renderReady = (ready: SetupSnapshot) => {
    if (!ready.profile) {
      return null;
    }
    const provider = ready.selectedProvider;
    const model = ready.selectedModel;
    const interview = ready.interview;
    const fit = interview.fit;
    const fitNeedsAction =
      interview.contextScope === "interview_context" &&
      (fit.status === "too_large" || fit.status === "unknown");
    const providerName = provider ? providerLabel(provider) : "No answer provider";
    const indexSummary = interview.resumeIndex;
    const detection = interview.detection ?? {
      mode: "local_only" as const,
      model: "gemini-decision-1",
      googleOptIn: false,
      shortPause: false,
    };
    const detectionLabel =
      detection.mode === "local_only"
        ? "Local only"
        : detection.mode === "hybrid"
          ? `Hybrid (${detection.model}, explicit Google Decisions opt-in${
              detection.shortPause ? ", short pause for simple questions" : ""
            })`
          : `Google Decisions (${detection.model}, explicit opt-in)`;
    const googleDecisionsFlow =
      detection.mode === "local_only"
        ? "Local only detection makes no Google Decisions requests."
        : " While listening is active with Auto-send on, Google Decisions receives eligible chat text, saved I said… notes, completed suggestions, pending speech and the latest speech (which can include earlier OpenRouter replies and personal details repeated in chat); it never receives original résumé/JD documents, project indexes, keys, raw audio or image data.";
    const destinations = provider
      ? `${providerName}${
          provider === "openrouter"
            ? " (which can forward requests to the selected model provider)"
            : ""
        } receives each approved answer request: ${
          interview.contextScope === "interview_context"
            ? "interview type, answer settings, current question, scoped history, reviewed résumé and job description text, corrections, and notes."
            : "Problem only sends the active problem, its explicitly related material, coding preferences, and trusted instructions; it omits the reviewed résumé, job description, their indexes, personal facts, and notes. Another speaker or the user could still include personal details in a task."
        } Model-list requests and key authorization go to ${providerName} during selection or explicit refresh.${googleDecisionsFlow} Deepgram receives audio from the selected call app or output device, plus the chosen language settings, only while listening is active; the reviewed résumé, job description, and local glossary are not sent to Deepgram.`
      : "Choose an answer provider to see the answer-request destination.";

    return (
      <section className="setup-step setup-step-wide ready-step" aria-labelledby="ready-title">
        <h1 id="ready-title" ref={readyHeadingRef} tabIndex={-1}>
          Setup summary
        </h1>
        <p className="setup-copy">
          Review the session setup. Both reviewed texts are pinned in RAM for this session; session
          content is not written to disk. Start opens a session with listening off. You can choose
          an audio source and start listening from the chat header.
        </p>
        <dl className="ready-summary">
          <div className="ready-row">
            <dt>Profile</dt>
            <dd>{ready.profile.displayName}</dd>
          </div>
          <div className="ready-row">
            <dt>Deepgram</dt>
            <dd>
              {ready.manualChat
                ? ready.keys.deepgram
                  ? "Manual chat selected (saved key kept, masked)"
                  : "Manual chat selected (no key saved)"
                : ready.keys.deepgram
                  ? "Saved key (masked)"
                  : "No key saved — listening and dependent controls stay disabled"}
            </dd>
          </div>
          <div className="ready-row">
            <dt>Answer provider</dt>
            <dd>{provider ? providerLabel(provider) : "Not selected"}</dd>
          </div>
          <div className="ready-row">
            <dt>Model</dt>
            <dd>
              {model
                ? `${model.name} (${model.id}) · ${visionLabel(model.vision)}`
                : "Not selected"}
            </dd>
          </div>
          <div className="ready-row">
            <dt>Interview type</dt>
            <dd>{interviewTypeLabel(interview.interviewType)}</dd>
          </div>
          <div className="ready-row">
            <dt>Language</dt>
            <dd>{interview.language}</dd>
          </div>
          <div className="ready-row">
            <dt>Context scope</dt>
            <dd>{scopeLabel(interview.contextScope)}</dd>
          </div>
          <div className="ready-row">
            <dt>Speech detection</dt>
            <dd>
              {detectionLabel}
              {detection.mode !== "local_only" && !ready.keys.gemini
                ? " · no Gemini key saved; Google routes will hold speech for manual review"
                : ""}
            </dd>
          </div>
          <div className="ready-row">
            <dt>Résumé</dt>
            <dd>
              {interview.resume
                ? `${formatCount(interview.resume.charCount)} characters pinned · ~${formatCount(
                    interview.resume.tokenEstimate,
                  )} tokens${
                    indexSummary
                      ? ` · indexed ${formatCount(indexSummary.paragraphCount)} paragraphs`
                      : ""
                  }`
                : "Not reviewed"}
            </dd>
          </div>
          <div className="ready-row">
            <dt>Job description</dt>
            <dd>
              {interview.jobDescription
                ? `${formatCount(
                    interview.jobDescription.charCount,
                  )} characters pinned · ~${formatCount(
                    interview.jobDescription.tokenEstimate,
                  )} tokens`
                : "Not reviewed"}
            </dd>
          </div>
          <div className="ready-row">
            <dt>Context fit</dt>
            <dd>
              {fit.message}
              {fit.responseAllowanceFallback
                ? " Response allowance uses a 4,096-token fallback because the model did not report a max output limit."
                : ""}
            </dd>
          </div>
          <div className="ready-row">
            <dt>Data destinations</dt>
            <dd>{destinations}</dd>
          </div>
        </dl>
        {!ready.keys.deepgram || ready.manualChat ? (
          <p className="setup-note">
            {ready.manualChat
              ? "Manual chat is selected; listening and dependent controls stay disabled."
              : "Listening stays disabled without a Deepgram key."}{" "}
            You can add a key later without losing chat.
          </p>
        ) : null}
        {!model ? (
          <p className="setup-note">Choose a model before starting an answer session.</p>
        ) : null}
        {startError ? (
          <p className="form-error" role="alert">
            {startError}
          </p>
        ) : null}
        {fitNeedsAction ? (
          <div className="setup-warning fit-warning">
            <p>{fit.message}</p>
            <div className="step-actions fit-actions">
              <button
                type="button"
                className="secondary-button"
                onClick={handleReadyEditDocuments}
              >
                Edit shorter copy
              </button>
              <button
                type="button"
                className="secondary-button"
                onClick={handleReadyChangeModel}
              >
                Change model
              </button>
            </div>
          </div>
        ) : null}
        <div className="ready-start-row">
          <button
            type="button"
            className="primary-button"
            disabled={
              !ready.selectedProvider ||
              !ready.selectedModel ||
              fitNeedsAction ||
              startBusy ||
              actionBusy
            }
            onClick={() => {
              void handleStartSession();
            }}
          >
            {startBusy ? "Starting..." : "Start manual chat"}
          </button>
          <p className="setup-note">
            {fitNeedsAction
              ? "Resolve the context-fit warning before starting."
              : "The session starts with listening off. End Session stops listening and returns to a blank Welcome."}
          </p>
        </div>
        <div className="ready-actions">
          <button type="button" className="secondary-button" onClick={handleReadyEditDeepgram}>
            Edit Deepgram key
          </button>
          <button type="button" className="secondary-button" onClick={handleReadyEditAnswerKey}>
            Edit answer key
          </button>
          <button type="button" className="secondary-button" onClick={handleReadyChangeModel}>
            Change model
          </button>
          <button type="button" className="secondary-button" onClick={handleReadyEditInterview}>
            Edit interview setup
          </button>
          <button type="button" className="secondary-button" onClick={handleReadyEditDocuments}>
            Edit résumé and JD
          </button>
        </div>
      </section>
    );
  };

  return (
    <div className="setup-flow">
      {step === "username" ? (
        <Welcome
          username={username}
          onUsernameChange={(value) => {
            setUsername(value);
            setUsernameError(null);
          }}
          inputRef={usernameInputRef}
          onSubmit={() => {
            void handleUsernameSubmit();
          }}
          submitting={usernameSubmitting}
          error={usernameError}
        />
      ) : null}

      {step === "confirm" && pendingNewProfile ? (
        <section className="setup-step" aria-labelledby="confirm-title">
          <h1 id="confirm-title">Create profile</h1>
          <p className="setup-copy">
            <strong>{pendingNewProfile.displayName}</strong> is not reserved on this computer.
            Continue to create this profile and reserve the username for this OS account.
          </p>
          {confirmError ? (
            <p className="form-error" role="alert">
              {confirmError}
            </p>
          ) : null}
          <div className="step-actions">
            <button
              type="button"
              className="secondary-button"
              disabled={confirmSubmitting}
              onClick={() => {
                if (confirmSubmitting) {
                  return;
                }
                maskAllSecrets();
                clearStepMessages();
                setConfirmError(null);
                setPendingNewProfile(null);
                goBack();
              }}
            >
              Back
            </button>
            <button
              ref={confirmContinueRef}
              type="button"
              className="primary-button"
              disabled={confirmSubmitting}
              onClick={() => {
                void handleConfirmSubmit();
              }}
            >
              {confirmSubmitting ? "Creating..." : "Continue"}
            </button>
          </div>
        </section>
      ) : null}

      {step === "deepgram" && snapshot?.profile ? (
        <section className="setup-step" aria-labelledby="deepgram-title">
          <p className="setup-profile-bar">Profile: {snapshot.profile.displayName}</p>
          <h1 id="deepgram-title">Deepgram key</h1>
          <p className="setup-copy">
            Deepgram transcribes audio while listening is active. You can skip this step and use
            manual chat instead.
          </p>
          <div className="data-flow-note">
            <strong>Data flow:</strong> While listening is active, audio from the selected app or
            explicitly selected output device plus chosen language settings is sent to Deepgram.
          </div>
          <CredentialField
            key={`deepgram-${snapshot.profile.profileKey}-${snapshot.setupGeneration}`}
            ref={deepgramRef}
            label="Deepgram API key"
            saved={snapshot.keys.deepgram}
            initialEditing={deepgramEditing}
            onSave={(secret) => handleSaveCredential("deepgram", secret)}
            onRemove={() => handleRemoveCredential("deepgram")}
            onReveal={() => handleRevealCredential("deepgram")}
            onBusyChange={setFieldBusy}
          />
          <p className="setup-status">
            {snapshot.manualChat
              ? "Manual chat selected. Listening and dependent controls stay disabled."
              : snapshot.keys.deepgram
                ? "A Deepgram key is saved in the OS credential vault."
                : "No Deepgram key saved. Listening and dependent controls stay disabled until a key is added."}
          </p>
          {deepgramActionError ? (
            <p className="form-error" role="alert">
              {deepgramActionError}
            </p>
          ) : null}
          <div className="step-actions step-actions-split">
            <button
              type="button"
              className="secondary-button"
              disabled={fieldBusy || actionBusy}
              onClick={handleDeepgramBack}
            >
              Back
            </button>
            <div className="step-actions-right">
              <button
                type="button"
                className="text-button"
                disabled={fieldBusy || actionBusy}
                onClick={() => {
                  void handleDeepgramSkip();
                }}
              >
                Skip for manual chat
              </button>
              <button
                type="button"
                className="primary-button"
                disabled={fieldBusy || actionBusy}
                onClick={() => {
                  void handleDeepgramContinue();
                }}
              >
                Continue
              </button>
            </div>
          </div>
        </section>
      ) : null}

      {step === "provider" && snapshot?.profile ? (
        <section className="setup-step" aria-labelledby="provider-title">
          <p className="setup-profile-bar">Profile: {snapshot.profile.displayName}</p>
          <h1 id="provider-title">Answer provider</h1>
          <p className="setup-copy">
            Choose where approved answer requests will go. Keys are stored in this login's OS
            credential vault.
          </p>
          <div className="provider-options" role="radiogroup" aria-label="Answer provider">
            <button
              type="button"
              role="radio"
              aria-checked={providerChoice === "openrouter"}
              className={`provider-option${providerChoice === "openrouter" ? " is-selected" : ""}`}
              disabled={fieldBusy || actionBusy}
              onClick={() => handleProviderChange("openrouter")}
            >
              <span className="provider-name">OpenRouter</span>
              <span className="provider-description">
                Routes requests to many model providers. OpenRouter can forward requests to the
                selected model provider.
              </span>
            </button>
            <button
              type="button"
              role="radio"
              aria-checked={providerChoice === "gemini"}
              className={`provider-option${providerChoice === "gemini" ? " is-selected" : ""}`}
              disabled={fieldBusy || actionBusy}
              onClick={() => handleProviderChange("gemini")}
            >
              <span className="provider-name">Google Gemini</span>
              <span className="provider-description">Direct requests to the Google Gemini API.</span>
            </button>
          </div>
          <div className="data-flow-note">
            <strong>Data flow:</strong> During model selection or explicit refresh,{" "}
            {providerLabel(providerChoice)} receives the model-list request and the saved key as
            authorization. For each approved answer attempt, it receives interview type, answer
            settings, the current question, scoped history, and the scoped context described in
            Interview setup (reviewed résumé/JD text and corrections in Interview context, or only
            the active problem material in Problem only).
          </div>
          {snapshot.selectedProvider && snapshot.selectedProvider !== providerChoice ? (
            <p className="setup-warning" role="status">
              Changing providers from {providerLabel(snapshot.selectedProvider)} to{" "}
              {providerLabel(providerChoice)}: future requests go to {providerLabel(providerChoice)}.
              Data already received by {providerLabel(snapshot.selectedProvider)} is not retracted.
            </p>
          ) : null}
          <CredentialField
            key={`provider-${providerChoice}-${snapshot.profile.profileKey}-${snapshot.setupGeneration}`}
            ref={providerRef}
            label={`${providerLabel(providerChoice)} API key`}
            saved={snapshot.keys[providerChoice]}
            initialEditing={answerEditing}
            onSave={(secret) => handleSaveCredential(providerChoice, secret)}
            onRemove={() => handleRemoveCredential(providerChoice)}
            onReveal={() => handleRevealCredential(providerChoice)}
            onBusyChange={setFieldBusy}
          />
          {providerActionError ? (
            <p className="form-error" role="alert">
              {providerActionError}
            </p>
          ) : null}
          <div className="step-actions">
            <button
              type="button"
              className="secondary-button"
              disabled={fieldBusy || actionBusy}
              onClick={handleProviderBack}
            >
              Back
            </button>
            <button
              type="button"
              className="primary-button"
              disabled={fieldBusy || actionBusy}
              onClick={() => {
                void handleProviderContinue();
              }}
            >
              Continue
            </button>
          </div>
        </section>
      ) : null}

      {step === "models" && snapshot?.profile ? (
        <div className="setup-step-stack">
          <p className="setup-profile-bar">Profile: {snapshot.profile.displayName}</p>
          <ModelsStep
            provider={snapshot.selectedProvider ?? providerChoice}
            snapshot={snapshot}
            initialSelectedModelId={
              snapshot.selectedModel &&
              snapshot.selectedModel.provider === (snapshot.selectedProvider ?? providerChoice)
                ? snapshot.selectedModel.id
                : null
            }
            onBack={() => {
              maskAllSecrets();
              clearStepMessages();
              goBack();
            }}
            onEditKey={handleModelsEditKey}
            onReady={handleModelsReady}
          />
        </div>
      ) : null}

      {step === "interview" && snapshot?.profile ? (
        <div className="setup-step-stack">
          <p className="setup-profile-bar">Profile: {snapshot.profile.displayName}</p>
          <InterviewStep
            interviewType={interviewType}
            contextScope={contextScope}
            transcription={transcriptionLanguage}
            detection={detection}
            savedInterviewType={snapshot.interview.interviewType}
            savedContextScope={snapshot.interview.contextScope}
            savedTranscription={snapshot.interview.transcription}
            savedDetection={snapshot.interview.detection ?? null}
            hasGeminiKey={snapshot.keys.gemini}
            detectionKeyField={
              <CredentialField
                key={`detector-gemini-${snapshot.profile.profileKey}-${snapshot.setupGeneration}`}
                ref={detectionGeminiRef}
                label="Gemini API key for Google Decisions"
                saved={snapshot.keys.gemini}
                onSave={(secret) => handleSaveCredential("gemini", secret)}
                onRemove={() => handleRemoveCredential("gemini")}
                onReveal={() => handleRevealCredential("gemini")}
                onBusyChange={setFieldBusy}
              />
            }
            hasPinnedDocuments={Boolean(
              snapshot.interview.resume && snapshot.interview.jobDescription,
            )}
            busy={fieldBusy || actionBusy}
            error={interviewActionError}
            onInterviewTypeChange={(value) => {
              setInterviewType(value);
              setInterviewActionError(null);
            }}
            onContextScopeChange={(value) => {
              setContextScope(value);
              setInterviewActionError(null);
            }}
            onTranscriptionChange={(value) => {
              setTranscriptionLanguage(value);
              setInterviewActionError(null);
            }}
            onDetectionChange={(value) => {
              setDetection(value);
              setInterviewActionError(null);
            }}
            onBack={handleInterviewBack}
            onContinue={() => {
              void handleInterviewContinue();
            }}
          />
        </div>
      ) : null}

      {step === "documents" && snapshot?.profile ? (
        <div className="setup-step-stack">
          <p className="setup-profile-bar">Profile: {snapshot.profile.displayName}</p>
          <DocumentsStep
            resumeText={resumeText}
            jobDescriptionText={jobDescriptionText}
            resumeSourceLabel={resumeSourceLabel}
            jdSourceLabel={jdSourceLabel}
            resumeError={resumeError}
            jdError={jdError}
            resumeExtracting={resumeExtracting}
            jdExtracting={jdExtracting}
            resumeReviewed={resumeReviewed}
            jdReviewed={jdReviewed}
            resumePinned={Boolean(snapshot.interview.resume)}
            jdPinned={Boolean(snapshot.interview.jobDescription)}
            busy={fieldBusy || actionBusy}
            navigationDisabled={resumeExtracting || jdExtracting}
            error={documentsActionError}
            canContinue={
              resumeReviewed &&
              jdReviewed &&
              resumeText.trim().length > 0 &&
              jobDescriptionText.trim().length > 0
            }
            onResumeTextChange={handleResumeTextChange}
            onJdTextChange={handleJdTextChange}
            onResumeFile={(file) => {
              void handleResumeFile(file);
            }}
            onJdFile={(file) => {
              void handleJdFile(file);
            }}
            onResumeReviewedChange={(reviewed) => {
              setResumeReviewed(reviewed);
              setDocumentsActionError(null);
            }}
            onJdReviewedChange={(reviewed) => {
              setJdReviewed(reviewed);
              setDocumentsActionError(null);
            }}
            onBack={handleDocumentsBack}
            onContinue={() => {
              void handleDocumentsContinue();
            }}
          />
        </div>
      ) : null}

      {step === "ready" && snapshot ? renderReady(snapshot) : null}
    </div>
  );
}
