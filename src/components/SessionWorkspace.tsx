import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { AnswerMarkdown } from "./AnswerMarkdown";
import { SessionModelDialog } from "./SessionModelDialog";
import type {
  AnswerAttempt,
  AnswerChannelEvent,
  AnswerProvider,
  AttemptStatus,
  AudioSourceCatalog,
  AutomationSnapshot,
  ContextScope,
  DetectorMode,
  DetectorSettings,
  GeminiThinkingSetting,
  GlossarySuggestion,
  GroundingConflict,
  GroundingPrompt,
  InterviewType,
  ListeningChangedPayload,
  ListeningSnapshot,
  ListeningState,
  QuestionRecord,
  ReplyTargetInput,
  ResponseMode,
  SendQuestionOutcome,
  SessionReviewDocuments,
  SessionSnapshot,
  SpeechDraft,
} from "../types";

const STANDARD_LANGUAGES: ReadonlyArray<string> = [
  "Python 3",
  "Python",
  "JavaScript",
  "TypeScript",
  "Java",
  "C++",
  "C#",
  "C",
  "Go",
  "Rust",
  "Kotlin",
  "Swift",
  "Ruby",
  "PHP",
  "SQL",
];

const RESPONSE_MODE_LABELS: Record<ResponseMode, string> = {
  auto: "Auto",
  hint: "Hint",
  approach: "Approach",
  both_solutions: "Both solutions",
  code_only: "Code only",
};

const RESPONSE_MODE_OPTIONS: ReadonlyArray<ResponseMode> = [
  "auto",
  "hint",
  "approach",
  "both_solutions",
  "code_only",
];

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

function formatBytes(value: number): string {
  if (value >= 1024 * 1024) {
    return `${(value / (1024 * 1024)).toFixed(1)} MB`;
  }
  if (value >= 1024) {
    return `${(value / 1024).toFixed(1)} KB`;
  }
  return `${value} B`;
}

function attemptStatusLabel(status: AttemptStatus): string {
  switch (status) {
    case "starting":
      return "Starting";
    case "streaming":
      return "Streaming";
    case "completed":
      return "Completed";
    case "stopped":
      return "Stopped";
    case "failed":
      return "Failed";
    case "incomplete":
      return "Incomplete";
  }
}

function findActiveAttempt(
  snapshot: SessionSnapshot,
): { question: QuestionRecord; attempt: AnswerAttempt } | null {
  const id = snapshot.activeAttemptId;
  if (!id) {
    return null;
  }
  for (const question of snapshot.questions) {
    const attempt = question.attempts.find((entry) => entry.id === id);
    if (attempt) {
      return { question, attempt };
    }
  }
  return null;
}

function findLastAttempt(snapshot: SessionSnapshot): AnswerAttempt | null {
  let last: AnswerAttempt | null = null;
  for (const question of snapshot.questions) {
    for (const attempt of question.attempts) {
      last = attempt;
    }
  }
  return last;
}

function lastCompletedProviderAttemptBefore(
  questions: QuestionRecord[],
  questionId: string,
): AnswerAttempt | null {
  let last: AnswerAttempt | null = null;
  for (const question of questions) {
    if (question.id === questionId) {
      break;
    }
    for (const attempt of question.attempts) {
      if (
        attempt.origin === "provider" &&
        attempt.status === "completed" &&
        attempt.text.trim().length > 0
      ) {
        last = attempt;
      }
    }
  }
  return last;
}

interface PendingDeltaChunk {
  seq: number;
  delta: string;
}

interface PendingDelta {
  sessionId: number;
  questionId: string;
  attemptId: string;
  chunks: PendingDeltaChunk[];
}

function listeningStateLabel(state: ListeningState): string {
  switch (state) {
    case "starting":
      return "Starting";
    case "listening":
      return "Listening";
    case "reconnecting":
      return "Reconnecting";
    case "stopping":
      return "Stopping";
    case "unavailable":
      return "Unavailable";
    default:
      return "Off";
  }
}

function speechDraftOriginLabel(origin: SpeechDraft["origin"]): string {
  switch (origin) {
    case "stopped":
      return "Stopped draft";
    case "interrupted":
      return "Interrupted speech";
    case "gap":
      return "Audio gap";
    default:
      return "Final turn";
  }
}

function automationStatusLabel(automation: AutomationSnapshot): string {
  switch (automation.status) {
    case "auto_send_local":
      return "Auto-send · Local";
    case "auto_send_hybrid":
      return "Auto-send · Hybrid";
    case "auto_send_google":
      return "Auto-send · Google";
    case "paused_for_review":
      return "Paused for review";
    default:
      return "Listening only";
  }
}

function detectorModeLabel(mode: DetectorMode): string {
  switch (mode) {
    case "hybrid":
      return "Hybrid";
    case "google_decisions":
      return "Google Decisions";
    default:
      return "Local only";
  }
}

function draftTextSegments(
  text: string,
  suggestions: GlossarySuggestion[],
): Array<{ text: string; highlighted: boolean }> {
  const ranges = [...suggestions]
    .filter((suggestion) => suggestion.start < suggestion.end)
    .sort((left, right) => left.start - right.start);
  if (ranges.length === 0) {
    return [{ text, highlighted: false }];
  }
  const segments: Array<{ text: string; highlighted: boolean }> = [];
  let cursor = 0;
  for (const range of ranges) {
    if (range.start > cursor) {
      segments.push({ text: text.slice(cursor, range.start), highlighted: false });
    }
    if (range.end > cursor) {
      segments.push({
        text: text.slice(Math.max(cursor, range.start), range.end),
        highlighted: true,
      });
      cursor = range.end;
    }
  }
  if (cursor < text.length) {
    segments.push({ text: text.slice(cursor), highlighted: false });
  }
  return segments;
}

interface SessionWorkspaceProps {
  initialSnapshot: SessionSnapshot;
  shortcutsPanelOpen: boolean;
  focusSignal: number;
  onSessionEnded: () => void;
  onListeningActivityChange?: (sessionId: number, active: boolean) => void;
}

export function SessionWorkspace({
  initialSnapshot,
  shortcutsPanelOpen,
  focusSignal,
  onSessionEnded,
  onListeningActivityChange,
}: SessionWorkspaceProps) {
  const [snapshot, setSnapshot] = useState<SessionSnapshot>(initialSnapshot);
  const snapshotRef = useRef<SessionSnapshot>(initialSnapshot);
  const [draft, setDraft] = useState("");
  const [composerError, setComposerError] = useState<string | null>(null);
  const [composerNotice, setComposerNotice] = useState<string | null>(null);
  const [activePrompt, setActivePrompt] = useState<GroundingPrompt | null>(null);
  const [sending, setSending] = useState(false);
  const sendingRef = useRef(false);
  const [aborting, setAborting] = useState(false);
  const [ending, setEnding] = useState(false);
  const [replyTarget, setReplyTarget] = useState<string>("auto");
  const [linkedCode, setLinkedCode] = useState<{
    questionId: string;
    attemptId: string;
    blockIndex: number;
    language: string | null;
    code: string;
  } | null>(null);
  const [noteEditingQuestionId, setNoteEditingQuestionId] = useState<string | null>(
    null,
  );
  const [noteDraft, setNoteDraft] = useState("");
  const [noteSaving, setNoteSaving] = useState(false);
  const [noteError, setNoteError] = useState<{
    questionId: string;
    message: string;
  } | null>(null);
  const [confirmingAttemptId, setConfirmingAttemptId] = useState<string | null>(
    null,
  );
  const [customLanguageMode, setCustomLanguageMode] = useState(false);
  const [customLanguageDraft, setCustomLanguageDraft] = useState(
    initialSnapshot.codeLanguagePreference ?? "",
  );
  const [conflictProjectPickerOpen, setConflictProjectPickerOpen] = useState(false);
  const [conflictCorrectionOpen, setConflictCorrectionOpen] = useState(false);
  const [conflictCorrectionText, setConflictCorrectionText] = useState("");
  const [contextCorrectionText, setContextCorrectionText] = useState("");
  const [conflictActionError, setConflictActionError] = useState<string | null>(null);
  const [promptNoteDraft, setPromptNoteDraft] = useState("");
  const [promptNoteSaving, setPromptNoteSaving] = useState(false);
  const [modelDialogOpen, setModelDialogOpen] = useState(false);
  const [paused, setPaused] = useState(false);
  const pausedRef = useRef(false);
  const [reviewDialogOpen, setReviewDialogOpen] = useState(false);
  const [reviewDocs, setReviewDocs] = useState<SessionReviewDocuments | null>(null);
  const [reviewResumeChecked, setReviewResumeChecked] = useState(false);
  const [reviewJdChecked, setReviewJdChecked] = useState(false);
  const [reviewBusy, setReviewBusy] = useState(false);
  const [reviewError, setReviewError] = useState<string | null>(null);
  const [showJump, setShowJump] = useState(false);
  const [highlightAttemptId, setHighlightAttemptId] = useState<string | null>(null);
  const [clockMs, setClockMs] = useState(() => Date.now());
  const [visibleQuestionCount, setVisibleQuestionCount] = useState(40);
  const [sourceCatalog, setSourceCatalog] = useState<AudioSourceCatalog | null>(null);
  const [sourceCatalogLoading, setSourceCatalogLoading] = useState(false);
  const [sourceCatalogError, setSourceCatalogError] = useState<string | null>(null);
  const [sourceSelectingId, setSourceSelectingId] = useState<string | null>(null);
  const [listeningActionBusy, setListeningActionBusy] = useState(false);
  const [editingDraftId, setEditingDraftId] = useState<string | null>(null);
  const [draftEditText, setDraftEditText] = useState("");
  const [draftBusyId, setDraftBusyId] = useState<string | null>(null);
  const [draftError, setDraftError] = useState<{ draftId: string; message: string } | null>(
    null,
  );
  const pendingSpeechDraftRef = useRef<{ id: string; text: string } | null>(null);
  const submissionRef = useRef<{ key: string; id: string } | null>(null);
  const submissionCounterRef = useRef(0);
  const showEarlierPreserveRef = useRef<{ height: number; top: number } | null>(null);
  const [selectedReferences, setSelectedReferences] = useState<Record<string, string[]>>({});
  const [detectorModeDraft, setDetectorModeDraft] = useState<DetectorMode>(
    initialSnapshot.listening.automation.mode,
  );
  const [detectorModelDraft, setDetectorModelDraft] = useState(
    initialSnapshot.listening.automation.detectorModel,
  );
  const [detectorShortPauseDraft, setDetectorShortPauseDraft] = useState(
    initialSnapshot.listening.automation.shortPause,
  );
  const [detectorOptInDraft, setDetectorOptInDraft] = useState(
    initialSnapshot.listening.automation.googleOptIn,
  );

  const channelRef = useRef<Channel<AnswerChannelEvent> | null>(null);
  const pendingDeltaRef = useRef<PendingDelta | null>(null);
  const rafRef = useRef<number | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const nearBottomRef = useRef(true);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const noteInputRef = useRef<HTMLInputElement>(null);
  const replySelectRef = useRef<HTMLSelectElement>(null);
  const customLanguageInputRef = useRef<HTMLInputElement>(null);

  const applySnapshot = useCallback((next: SessionSnapshot) => {
    const current = snapshotRef.current;
    if (next.sessionId !== current.sessionId) {
      return;
    }
    if (next.revision < current.revision) {
      return;
    }
    const localAttempts = new Map<string, AnswerAttempt>();
    for (const question of current.questions) {
      for (const attempt of question.attempts) {
        localAttempts.set(attempt.id, attempt);
      }
    }
    let mergedAny = false;
    const mergedQuestions = next.questions.map((question) => {
      let questionChanged = false;
      const attempts = question.attempts.map((attempt) => {
        const local = localAttempts.get(attempt.id);
        if (
          local &&
          local.deltaSeq > attempt.deltaSeq &&
          (attempt.status === "starting" || attempt.status === "streaming")
        ) {
          questionChanged = true;
          const nextStatus: AttemptStatus =
            local.status === "streaming" ? "streaming" : attempt.status;
          return {
            ...attempt,
            text: local.text,
            deltaSeq: local.deltaSeq,
            status: nextStatus,
          };
        }
        return attempt;
      });
      if (!questionChanged) {
        return question;
      }
      mergedAny = true;
      return { ...question, attempts };
    });
    const mergedQuestionsValue = mergedAny ? { ...next, questions: mergedQuestions } : next;
    const merged =
      mergedQuestionsValue.listening.sequence < current.listening.sequence
        ? { ...mergedQuestionsValue, listening: current.listening }
        : mergedQuestionsValue;
    snapshotRef.current = merged;
    setSnapshot(merged);
  }, []);

  const applyListeningUpdate = useCallback(
    (incoming: ListeningSnapshot, sessionRevision?: number) => {
      const current = snapshotRef.current;
      if (incoming.sequence < current.listening.sequence) {
        return;
      }
      const next: SessionSnapshot = {
        ...current,
        revision:
          sessionRevision !== undefined
            ? Math.max(current.revision, sessionRevision)
            : current.revision,
        listening: incoming,
      };
      snapshotRef.current = next;
      setSnapshot(next);
    },
    [],
  );

  const applyDeltaNow = useCallback(
    (
      sessionId: number,
      questionId: string,
      attemptId: string,
      seq: number,
      delta: string,
    ) => {
      const current = snapshotRef.current;
      if (current.sessionId !== sessionId) {
        return;
      }
      let found = false;
      const questions = current.questions.map((question) => {
        if (question.id !== questionId) {
          return question;
        }
        const attempts = question.attempts.map((attempt) => {
          if (attempt.id !== attemptId || seq <= attempt.deltaSeq) {
            return attempt;
          }
          found = true;
          const nextStatus: AttemptStatus =
            attempt.status === "starting" ? "streaming" : attempt.status;
          return {
            ...attempt,
            status: nextStatus,
            text: attempt.text + delta,
            deltaSeq: seq,
          };
        });
        return found ? { ...question, attempts } : question;
      });
      if (!found) {
        return;
      }
      const next = { ...current, questions };
      snapshotRef.current = next;
      setSnapshot(next);
    },
    [],
  );

  const flushPendingDelta = useCallback(() => {
    if (rafRef.current !== null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    const pending = pendingDeltaRef.current;
    pendingDeltaRef.current = null;
    if (!pending || pending.chunks.length === 0) {
      return;
    }
    const current = snapshotRef.current;
    if (current.sessionId !== pending.sessionId) {
      return;
    }
    let currentSeq = 0;
    for (const question of current.questions) {
      if (question.id !== pending.questionId) {
        continue;
      }
      const attempt = question.attempts.find((entry) => entry.id === pending.attemptId);
      if (attempt) {
        currentSeq = attempt.deltaSeq;
      }
      break;
    }
    let combined = "";
    let finalSeq = currentSeq;
    for (const chunk of pending.chunks) {
      if (chunk.seq > finalSeq) {
        combined += chunk.delta;
        finalSeq = chunk.seq;
      }
    }
    if (combined.length === 0) {
      return;
    }
    applyDeltaNow(
      pending.sessionId,
      pending.questionId,
      pending.attemptId,
      finalSeq,
      combined,
    );
  }, [applyDeltaNow]);

  const schedulePendingFlush = useCallback(() => {
    if (rafRef.current !== null) {
      return;
    }
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = null;
      const pending = pendingDeltaRef.current;
      pendingDeltaRef.current = null;
      if (!pending || pending.chunks.length === 0) {
        return;
      }
      const current = snapshotRef.current;
      if (current.sessionId !== pending.sessionId) {
        return;
      }
      let currentSeq = 0;
      for (const question of current.questions) {
        if (question.id !== pending.questionId) {
          continue;
        }
        const attempt = question.attempts.find(
          (entry) => entry.id === pending.attemptId,
        );
        if (attempt) {
          currentSeq = attempt.deltaSeq;
        }
        break;
      }
      let combined = "";
      let finalSeq = currentSeq;
      for (const chunk of pending.chunks) {
        if (chunk.seq > finalSeq) {
          combined += chunk.delta;
          finalSeq = chunk.seq;
        }
      }
      if (combined.length === 0) {
        return;
      }
      applyDeltaNow(
        pending.sessionId,
        pending.questionId,
        pending.attemptId,
        finalSeq,
        combined,
      );
    });
  }, [applyDeltaNow]);

  const handleChannelEvent = useCallback(
    (event: AnswerChannelEvent) => {
      if (event.type === "accepted") {
        applySnapshot(event.snapshot);
        if (pausedRef.current && event.snapshot.activeAttemptId) {
          void invoke<void>("abort_answer", {
            sessionId: event.snapshot.sessionId,
            attemptId: event.snapshot.activeAttemptId,
          }).catch(() => {});
        }
        return;
      }
      if (event.type === "done") {
        if (rafRef.current !== null) {
          cancelAnimationFrame(rafRef.current);
          rafRef.current = null;
        }
        pendingDeltaRef.current = null;
        setAborting(false);
        setClockMs(Date.now());
        if (event.sessionId === snapshotRef.current.sessionId) {
          applySnapshot(event.snapshot);
        }
        return;
      }
      if (event.sessionId !== snapshotRef.current.sessionId) {
        return;
      }
      const current = snapshotRef.current;
      const question = current.questions.find((entry) => entry.id === event.questionId);
      const attempt = question?.attempts.find((entry) => entry.id === event.attemptId);
      if (!attempt || event.seq <= attempt.deltaSeq) {
        return;
      }
      const pending = pendingDeltaRef.current;
      if (attempt.text.length === 0 && pending === null) {
        applyDeltaNow(
          event.sessionId,
          event.questionId,
          event.attemptId,
          event.seq,
          event.delta,
        );
        return;
      }
      if (
        pending &&
        (pending.questionId !== event.questionId || pending.attemptId !== event.attemptId)
      ) {
        flushPendingDelta();
      }
      const currentPending = pendingDeltaRef.current;
      if (currentPending) {
        currentPending.chunks.push({ seq: event.seq, delta: event.delta });
      } else {
        pendingDeltaRef.current = {
          sessionId: event.sessionId,
          questionId: event.questionId,
          attemptId: event.attemptId,
          chunks: [{ seq: event.seq, delta: event.delta }],
        };
      }
      schedulePendingFlush();
    },
    [applyDeltaNow, applySnapshot, flushPendingDelta, schedulePendingFlush],
  );

  useEffect(() => {
    const timer = window.setTimeout(() => composerRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, [focusSignal]);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null) {
        cancelAnimationFrame(rafRef.current);
      }
      pendingDeltaRef.current = null;
      channelRef.current = null;
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen<AnswerChannelEvent>("answer-channel", (event) => {
      if (disposed) {
        return;
      }
      handleChannelEvent(event.payload);
    })
      .then((cleanup) => {
        if (disposed) {
          cleanup();
        } else {
          unlisten = cleanup;
        }
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [handleChannelEvent]);

  useEffect(() => {
    const automation = snapshot.listening.automation;
    setDetectorModeDraft(automation.mode);
    setDetectorModelDraft(automation.detectorModel);
    setDetectorShortPauseDraft(automation.shortPause);
    setDetectorOptInDraft(automation.googleOptIn);
  }, [
    snapshot.listening.automation.mode,
    snapshot.listening.automation.detectorModel,
    snapshot.listening.automation.shortPause,
    snapshot.listening.automation.googleOptIn,
  ]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen<ListeningChangedPayload>("listening-changed", (event) => {
      if (disposed) {
        return;
      }
      const payload = event.payload;
      if (payload.sessionId !== snapshotRef.current.sessionId) {
        return;
      }
      applyListeningUpdate(payload.listening, payload.sessionRevision);
    })
      .then((cleanup) => {
        if (disposed) {
          cleanup();
        } else {
          unlisten = cleanup;
        }
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [applyListeningUpdate]);

  useEffect(() => {
    let disposed = false;
    setSourceCatalogLoading(true);
    setSourceCatalogError(null);
    void invoke<AudioSourceCatalog>("list_audio_sources")
      .then((catalog) => {
        if (!disposed) {
          setSourceCatalog(catalog);
        }
      })
      .catch(() => {
        if (!disposed) {
          setSourceCatalogError("The audio source list could not be loaded.");
        }
      })
      .finally(() => {
        if (!disposed) {
          setSourceCatalogLoading(false);
        }
      });
    return () => {
      disposed = true;
    };
  }, []);

  const currentListeningActive =
    snapshot.listening.desired ||
    snapshot.listening.state === "starting" ||
    snapshot.listening.state === "listening" ||
    snapshot.listening.state === "reconnecting" ||
    snapshot.listening.state === "stopping";

  useEffect(() => {
    onListeningActivityChange?.(snapshot.sessionId, currentListeningActive);
  }, [onListeningActivityChange, snapshot.sessionId, currentListeningActive]);

  useEffect(() => {
    const handleVisibilityChange = () => {
      if (document.visibilityState !== "hidden") {
        return;
      }
      pausedRef.current = true;
      setPaused(true);
      const current = snapshotRef.current;
      if (current.activeAttemptId) {
        void invoke<void>("abort_answer", {
          sessionId: current.sessionId,
          attemptId: current.activeAttemptId,
        }).catch(() => {});
      }
      if (
        current.listening.desired ||
        current.listening.state === "starting" ||
        current.listening.state === "listening" ||
        current.listening.state === "reconnecting"
      ) {
        void invoke<ListeningSnapshot | null>("stop_listening", {
          sessionId: current.sessionId,
        }).catch(() => {});
      }
    };
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => document.removeEventListener("visibilitychange", handleVisibilityChange);
  }, []);

  useEffect(() => {
    if (noteEditingQuestionId) {
      const timer = window.setTimeout(() => noteInputRef.current?.focus(), 0);
      return () => window.clearTimeout(timer);
    }
    return undefined;
  }, [noteEditingQuestionId]);

  useEffect(() => {
    if (customLanguageMode) {
      const timer = window.setTimeout(() => customLanguageInputRef.current?.focus(), 0);
      return () => window.clearTimeout(timer);
    }
    return undefined;
  }, [customLanguageMode]);

  useEffect(() => {
    if (!highlightAttemptId) {
      return undefined;
    }
    const element = document.getElementById(`attempt-${highlightAttemptId}`);
    element?.scrollIntoView({ block: "center", behavior: "smooth" });
    const timer = window.setTimeout(() => setHighlightAttemptId(null), 2000);
    return () => window.clearTimeout(timer);
  }, [highlightAttemptId]);

  const hasRetryDelay = useMemo(
    () =>
      snapshot.questions.some((question) =>
        question.attempts.some(
          (attempt) =>
            attempt.retryAvailableAtMs !== null &&
            attempt.retryAvailableAtMs > clockMs,
        ),
      ),
    [snapshot.questions, clockMs],
  );

  useEffect(() => {
    if (!hasRetryDelay) {
      return undefined;
    }
    const timer = window.setInterval(() => setClockMs(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, [hasRetryDelay]);

  const updateScrollState = useCallback(() => {
    const element = scrollRef.current;
    if (!element) {
      return;
    }
    const near =
      element.scrollHeight - element.scrollTop - element.clientHeight < 72;
    nearBottomRef.current = near;
    setShowJump(!near && element.scrollHeight > element.clientHeight + 4);
  }, []);

  useLayoutEffect(() => {
    const element = scrollRef.current;
    if (!element) {
      return;
    }
    if (showEarlierPreserveRef.current) {
      const saved = showEarlierPreserveRef.current;
      showEarlierPreserveRef.current = null;
      element.scrollTop = saved.top + (element.scrollHeight - saved.height);
      return;
    }
    if (nearBottomRef.current) {
      element.scrollTop = element.scrollHeight;
    }
  }, [snapshot, visibleQuestionCount]);

  const runSnapshotCommand = useCallback(
    async (
      command: string,
      args: Record<string, unknown>,
      onError?: (message: string) => void,
    ): Promise<SessionSnapshot | null> => {
      const current = snapshotRef.current;
      try {
        const next = await invoke<SessionSnapshot>(command, {
          ...args,
          sessionId: current.sessionId,
          baseRevision: current.revision,
        });
        applySnapshot(next);
        return next;
      } catch (error: unknown) {
        const message = errorText(error, "The session could not be updated.");
        if (onError) {
          onError(message);
        } else {
          setComposerError(message);
        }
        return null;
      }
    },
    [applySnapshot],
  );

  const submitQuestion = async (
    textOverride?: string,
    allowPersonalInProblemOnly = false,
    speechDraftId: string | null = null,
    options?: { replyToQuestionIds?: string[]; replaceCurrent?: boolean },
  ) => {
    const current = snapshotRef.current;
    if (current.activeAttemptId && !options?.replaceCurrent) {
      setComposerError("Abort the current answer before sending another question.");
      return;
    }
    if (sendingRef.current) {
      return;
    }
    const raw =
      speechDraftId !== null
        ? (textOverride ??
          current.listening.drafts.find((entry) => entry.id === speechDraftId)?.text ??
          "")
        : (textOverride ?? draft);
    const trimmed = raw.trim();
    if (trimmed.length === 0) {
      return;
    }
    const submissionKey = speechDraftId
      ? `speech:${speechDraftId}:${trimmed}`
      : `typed:${trimmed}`;
    if (!submissionRef.current || submissionRef.current.key !== submissionKey) {
      submissionCounterRef.current += 1;
      submissionRef.current = {
        key: submissionKey,
        id: `${Date.now()}-${submissionCounterRef.current}`,
      };
    }
    const submissionId = submissionRef.current.id;
    const codingType =
      current.interviewType === "coding" || current.interviewType === "technical";
    let replyTargetInput: ReplyTargetInput | null = null;
    if (codingType && replyTarget !== "auto") {
      if (replyTarget === "new") {
        replyTargetInput = { newTopic: true, topicId: null };
      } else {
        replyTargetInput = { newTopic: false, topicId: replyTarget };
      }
    }
    sendingRef.current = true;
    setSending(true);
    setComposerError(null);
    setComposerNotice(null);
    setActivePrompt(null);
    pendingSpeechDraftRef.current = null;
    const channel = new Channel<AnswerChannelEvent>();
    channel.onmessage = handleChannelEvent;
    channelRef.current = channel;
    try {
      const outcome = await invoke<SendQuestionOutcome>("send_question", {
        sessionId: current.sessionId,
        text: trimmed,
        replyTarget: replyTargetInput,
        linkedCode: linkedCode
          ? {
              questionId: linkedCode.questionId,
              attemptId: linkedCode.attemptId,
              blockIndex: linkedCode.blockIndex,
            }
          : null,
        baseRevision: current.revision,
        allowPersonalInProblemOnly,
        speechDraftId,
        submissionId,
        replyToQuestionIds: options?.replyToQuestionIds ?? null,
        replaceCurrent: options?.replaceCurrent ?? false,
        channel,
      });
      if (outcome.status === "accepted" || outcome.status === "drafted") {
        pendingSpeechDraftRef.current = null;
        submissionRef.current = null;
        if (outcome.status === "drafted") {
          setComposerNotice(
            outcome.message ?? "The speech was kept as a review draft. Nothing was sent.",
          );
        }
        if (speechDraftId === null && outcome.status === "accepted") {
          setDraft((current) =>
            current === raw || current.trim() === trimmed ? "" : current,
          );
        }
        setLinkedCode((current) =>
          current &&
          linkedCode &&
          current.attemptId === linkedCode.attemptId &&
          current.blockIndex === linkedCode.blockIndex
            ? null
            : current,
        );
        if (outcome.status === "accepted") {
          setReplyTarget("auto");
          setActivePrompt(null);
        }
      } else {
        pendingSpeechDraftRef.current =
          speechDraftId !== null ? { id: speechDraftId, text: trimmed } : null;
        setActivePrompt(outcome.prompt ?? null);
        setComposerError(outcome.message ?? "The message was not sent.");
      }
    } catch (error: unknown) {
      pendingSpeechDraftRef.current = null;
      setComposerError(errorText(error, "The message could not be sent."));
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  const handleRetry = async (questionId: string) => {
    const current = snapshotRef.current;
    if (current.activeAttemptId || sendingRef.current) {
      return;
    }
    sendingRef.current = true;
    setSending(true);
    setComposerError(null);
    setComposerNotice(null);
    setActivePrompt(null);
    const channel = new Channel<AnswerChannelEvent>();
    channel.onmessage = handleChannelEvent;
    channelRef.current = channel;
    try {
      await invoke<void>("retry_answer", {
        sessionId: current.sessionId,
        questionId,
        baseRevision: current.revision,
        channel,
      });
    } catch (error: unknown) {
      setComposerError(errorText(error, "The answer could not be retried."));
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  const handleAbort = useCallback(() => {
    const current = snapshotRef.current;
    const attemptId = current.activeAttemptId;
    if (!attemptId) {
      return;
    }
    setAborting(true);
    setComposerError(null);
    void invoke<void>("abort_answer", {
      sessionId: current.sessionId,
      attemptId,
    }).catch((error: unknown) => {
      setAborting(false);
      setComposerError(errorText(error, "The answer could not be stopped."));
    });
  }, []);

  const handleStartListening = async () => {
    if (listeningActionBusy) {
      return;
    }
    const current = snapshotRef.current;
    setListeningActionBusy(true);
    setComposerError(null);
    try {
      const next = await invoke<ListeningSnapshot>("start_listening", {
        sessionId: current.sessionId,
      });
      applyListeningUpdate(next);
    } catch (error: unknown) {
      setComposerError(errorText(error, "Listening could not start."));
    } finally {
      setListeningActionBusy(false);
    }
  };

  const handleStopListening = async () => {
    const current = snapshotRef.current;
    if (listeningActionBusy) {
      return;
    }
    setListeningActionBusy(true);
    setComposerError(null);
    try {
      const next = await invoke<ListeningSnapshot | null>("stop_listening", {
        sessionId: current.sessionId,
      });
      if (next) {
        applyListeningUpdate(next);
      }
    } catch (error: unknown) {
      setComposerError(errorText(error, "Listening could not be stopped."));
    } finally {
      setListeningActionBusy(false);
    }
  };

  const handleSelectAudioSource = async (sourceId: string) => {
    if (sourceSelectingId !== null) {
      return;
    }
    const current = snapshotRef.current;
    if (sourceId === current.listening.selectedSourceId) {
      return;
    }
    setSourceSelectingId(sourceId);
    setSourceCatalogError(null);
    setComposerError(null);
    try {
      const next = await invoke<SessionSnapshot>("select_listening_source", {
        sessionId: current.sessionId,
        sourceId,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      setComposerNotice(
        "Audio source selected. Start listening when ready; the microphone is never used.",
      );
    } catch (error: unknown) {
      setSourceCatalogError(errorText(error, "The audio source could not be selected."));
    } finally {
      setSourceSelectingId(null);
    }
  };

  const openDraftEditor = (draft: SpeechDraft) => {
    setEditingDraftId(draft.id);
    setDraftEditText(draft.text);
    setDraftError(null);
  };

  const closeDraftEditor = () => {
    setEditingDraftId(null);
    setDraftEditText("");
  };

  const handleSaveDraft = async (draftId: string) => {
    if (draftBusyId) {
      return;
    }
    if (draftEditText.trim().length === 0) {
      setDraftError({ draftId, message: "Enter draft text or discard the draft." });
      return;
    }
    const current = snapshotRef.current;
    setDraftBusyId(draftId);
    setDraftError(null);
    try {
      const next = await invoke<SessionSnapshot>("edit_speech_draft", {
        sessionId: current.sessionId,
        draftId,
        text: draftEditText,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      closeDraftEditor();
      setComposerNotice("Speech draft updated locally. Nothing was sent.");
    } catch (error: unknown) {
      setDraftError({
        draftId,
        message: errorText(error, "The speech draft could not be saved."),
      });
    } finally {
      setDraftBusyId(null);
    }
  };

  const handleClearDraft = async (draftId: string) => {
    if (draftBusyId) {
      return;
    }
    const current = snapshotRef.current;
    setDraftBusyId(draftId);
    setDraftError(null);
    try {
      const next = await invoke<SessionSnapshot>("clear_speech_draft", {
        sessionId: current.sessionId,
        draftId,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      if (editingDraftId === draftId) {
        closeDraftEditor();
      }
      setComposerNotice("Speech draft discarded. Nothing was sent.");
    } catch (error: unknown) {
      setDraftError({
        draftId,
        message: errorText(error, "The speech draft could not be discarded."),
      });
    } finally {
      setDraftBusyId(null);
    }
  };

  const handleApplySuggestion = async (
    draftId: string,
    suggestionId: string,
    replacement: string,
  ) => {
    if (draftBusyId) {
      return;
    }
    const current = snapshotRef.current;
    setDraftBusyId(draftId);
    setDraftError(null);
    try {
      const next = await invoke<SessionSnapshot>("apply_speech_correction", {
        sessionId: current.sessionId,
        draftId,
        suggestionId,
        replacement,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      setComposerNotice("Wording updated in the local speech draft. Review it before sending.");
    } catch (error: unknown) {
      setDraftError({
        draftId,
        message: errorText(error, "That wording suggestion could not be applied."),
      });
    } finally {
      setDraftBusyId(null);
    }
  };

  const handleCombineDraft = async (draft: SpeechDraft) => {
    if (draftBusyId) {
      return;
    }
    const current = snapshotRef.current;
    setDraftBusyId(draft.id);
    setDraftError(null);
    try {
      const next = await invoke<SessionSnapshot>("clear_speech_draft", {
        sessionId: current.sessionId,
        draftId: draft.id,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      setDraft((typed) => {
        const trimmedTyped = typed.trim();
        return trimmedTyped.length > 0 ? `${draft.text}\n${typed}` : draft.text;
      });
      if (editingDraftId === draft.id) {
        closeDraftEditor();
      }
      setComposerNotice(
        "Speech draft combined into the typed composer. Nothing is sent until you press Send.",
      );
      window.setTimeout(() => composerRef.current?.focus(), 0);
    } catch (error: unknown) {
      setDraftError({
        draftId: draft.id,
        message: errorText(error, "The speech draft could not be combined with typed text."),
      });
    } finally {
      setDraftBusyId(null);
    }
  };

  const handleSendDraft = (draft: SpeechDraft) => {
    const selectedIds = selectedReferences[draft.id] ?? [];
    const usesExplicitReferences =
      draft.referenceCandidates.length > 0 && selectedIds.length > 0;
    void submitQuestion(
      draft.text,
      false,
      draft.id,
      usesExplicitReferences ? { replyToQuestionIds: selectedIds } : undefined,
    );
  };

  const handleToggleReference = (draftId: string, questionId: string, checked: boolean) => {
    setSelectedReferences((current) => {
      const existing = current[draftId] ?? [];
      const next = checked
        ? [...existing, questionId]
        : existing.filter((id) => id !== questionId);
      return { ...current, [draftId]: next };
    });
  };

  const handleSendNow = async () => {
    if (sendingRef.current) {
      return;
    }
    const current = snapshotRef.current;
    if (current.activeAttemptId) {
      setComposerError(
        "Abort the current answer, or stop it and send a queued question, before using Send now.",
      );
      return;
    }
    sendingRef.current = true;
    setSending(true);
    setComposerError(null);
    setComposerNotice(null);
    const channel = new Channel<AnswerChannelEvent>();
    channel.onmessage = handleChannelEvent;
    channelRef.current = channel;
    try {
      const outcome = await invoke<SendQuestionOutcome>("send_now", {
        sessionId: current.sessionId,
        baseRevision: current.revision,
        channel,
      });
      if (outcome.status === "drafted") {
        setComposerNotice(
          outcome.message ?? "The visible speech was kept as a review draft.",
        );
      } else if (outcome.status !== "accepted") {
        setActivePrompt(outcome.prompt ?? null);
        setComposerError(outcome.message ?? "The live speech could not be sent.");
      }
    } catch (error: unknown) {
      setComposerError(errorText(error, "The live speech could not be sent now."));
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  const handleSendQueued = async () => {
    if (sendingRef.current) {
      return;
    }
    const current = snapshotRef.current;
    if (!current.listening.automation.queued) {
      return;
    }
    sendingRef.current = true;
    setSending(true);
    setComposerError(null);
    setComposerNotice(null);
    setActivePrompt(null);
    const channel = new Channel<AnswerChannelEvent>();
    channel.onmessage = handleChannelEvent;
    channelRef.current = channel;
    try {
      const outcome = await invoke<SendQuestionOutcome>("send_queued_automatic", {
        sessionId: current.sessionId,
        baseRevision: current.revision,
        channel,
      });
      if (outcome.status === "drafted") {
        setComposerNotice(
          outcome.message ?? "The queued speech was kept as a review draft.",
        );
      } else if (outcome.status !== "accepted") {
        setActivePrompt(outcome.prompt ?? null);
        setComposerError(outcome.message ?? "The queued question could not be sent.");
      }
    } catch (error: unknown) {
      setComposerError(errorText(error, "The queued question could not be sent."));
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  const handleCancelQueued = async () => {
    const current = snapshotRef.current;
    setComposerError(null);
    try {
      const next = await invoke<SessionSnapshot>("clear_queued_automatic", {
        sessionId: current.sessionId,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      setComposerNotice("Queued automatic question cancelled.");
    } catch (error: unknown) {
      setComposerError(errorText(error, "The queued question could not be cancelled."));
    }
  };

  const handleMergeDraft = async (draft: SpeechDraft) => {
    if (sendingRef.current) {
      return;
    }
    const current = snapshotRef.current;
    sendingRef.current = true;
    setSending(true);
    setComposerError(null);
    setComposerNotice(null);
    setActivePrompt(null);
    const channel = new Channel<AnswerChannelEvent>();
    channel.onmessage = handleChannelEvent;
    channelRef.current = channel;
    try {
      const outcome = await invoke<SendQuestionOutcome>("merge_and_regenerate", {
        sessionId: current.sessionId,
        draftId: draft.id,
        baseRevision: current.revision,
        channel,
      });
      if (outcome.status !== "accepted") {
        setActivePrompt(outcome.prompt ?? null);
        setComposerError(outcome.message ?? "The merged request was not sent.");
      }
    } catch (error: unknown) {
      setComposerError(errorText(error, "The merged request could not be sent."));
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  const handleAutoSendToggle = async () => {
    if (listeningActionBusy) {
      return;
    }
    const current = snapshotRef.current;
    setListeningActionBusy(true);
    setComposerError(null);
    try {
      const next = await invoke<SessionSnapshot>("set_session_auto_send", {
        sessionId: current.sessionId,
        enabled: !current.listening.automation.autoSend,
        baseRevision: current.revision,
      });
      applySnapshot(next);
    } catch (error: unknown) {
      setComposerError(errorText(error, "Auto-send could not be changed."));
    } finally {
      setListeningActionBusy(false);
    }
  };

  const handleApplyDetectorSettings = async (settings: DetectorSettings) => {
    const current = snapshotRef.current;
    setComposerError(null);
    if (
      settings.mode !== "local_only" &&
      !settings.googleOptIn
    ) {
      setComposerError(
        "Explicitly opt in to Google Decisions before selecting Hybrid or Google Decisions.",
      );
      return;
    }
    if (
      settings.mode !== "local_only" &&
      settings.googleOptIn &&
      !current.listening.automation.googleKeyConfigured
    ) {
      setComposerError(
        "Save a Gemini key in setup before using Google Decisions. End the session to edit keys.",
      );
      return;
    }
    try {
      const next = await invoke<SessionSnapshot>("set_session_detector", {
        sessionId: current.sessionId,
        settings,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      setComposerNotice(
        "Detection settings updated. Existing automatic work was invalidated; fresh speech is required and held drafts were not released.",
      );
    } catch (error: unknown) {
      setComposerError(errorText(error, "Detection settings could not be updated."));
    }
  };

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.repeat || event.defaultPrevented) {
        return;
      }
      if (shortcutsPanelOpen) {
        return;
      }
      if (modelDialogOpen) {
        event.preventDefault();
        setModelDialogOpen(false);
        return;
      }
      if (reviewDialogOpen) {
        event.preventDefault();
        if (!reviewBusy) {
          setReviewDialogOpen(false);
        }
        return;
      }
      const target = event.target;
      if (target instanceof Element && target.closest("[data-escape-owner]")) {
        return;
      }
      if (noteEditingQuestionId !== null) {
        event.preventDefault();
        setNoteEditingQuestionId(null);
        setNoteDraft("");
        return;
      }
      if (snapshotRef.current.activeAttemptId) {
        event.preventDefault();
        handleAbort();
      }
    };
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [
    shortcutsPanelOpen,
    modelDialogOpen,
    reviewDialogOpen,
    reviewBusy,
    noteEditingQuestionId,
    handleAbort,
  ]);

  const handleEndSession = async () => {
    if (ending) {
      return;
    }
    setEnding(true);
    setComposerError(null);
    try {
      await invoke<void>("end_session", {
        sessionId: snapshotRef.current.sessionId,
      });
      onSessionEnded();
    } catch (error: unknown) {
      setEnding(false);
      setComposerError(errorText(error, "The session could not be ended."));
    }
  };

  const openNoteEditor = (questionId: string) => {
    const question = snapshotRef.current.questions.find((entry) => entry.id === questionId);
    setNoteDraft(question?.note?.text ?? "");
    setNoteError(null);
    setNoteEditingQuestionId(questionId);
    void invoke<void>("begin_note_edit", {
      sessionId: snapshotRef.current.sessionId,
    }).catch(() => {});
  };

  const closeNoteEditor = () => {
    setNoteEditingQuestionId(null);
    setNoteDraft("");
  };

  const handleSaveNote = async (questionId: string) => {
    if (noteSaving) {
      return;
    }
    if (noteDraft.trim().length === 0) {
      setNoteError({ questionId, message: "Enter a short note." });
      return;
    }
    setNoteSaving(true);
    setNoteError(null);
    try {
      const next = await runSnapshotCommand(
        "save_i_said",
        { questionId, text: noteDraft },
        (message) => setNoteError({ questionId, message }),
      );
      if (next) {
        setNoteEditingQuestionId(null);
        setNoteDraft("");
        setActivePrompt(null);
        setComposerNotice(
          "Note saved locally. It may be included in future eligible requests; saving sends no request.",
        );
      }
    } finally {
      setNoteSaving(false);
    }
  };

  const handleRemoveNote = async (questionId: string) => {
    if (noteSaving) {
      return;
    }
    setNoteSaving(true);
    setNoteError(null);
    try {
      const next = await runSnapshotCommand(
        "remove_i_said",
        { questionId },
        (message) => setNoteError({ questionId, message }),
      );
      if (next) {
        if (noteEditingQuestionId === questionId) {
          closeNoteEditor();
        }
        setActivePrompt(null);
        setComposerNotice("I said note removed locally.");
      }
    } finally {
      setNoteSaving(false);
    }
  };

  const handleConfirmAnswer = async (questionId: string, attemptId: string) => {
    if (confirmingAttemptId) {
      return;
    }
    setConfirmingAttemptId(attemptId);
    setNoteError(null);
    try {
      const next = await runSnapshotCommand(
        "confirm_used_answer",
        { questionId, attemptId },
        (message) => setNoteError({ questionId, message }),
      );
      if (next) {
        setActivePrompt(null);
        setComposerNotice(
          "Saved as a confirmed I said note linked to this suggestion. It may be included in future eligible requests.",
        );
      }
    } finally {
      setConfirmingAttemptId(null);
    }
  };

  const handleProjectChange = async (projectId: string) => {
    setComposerError(null);
    setConflictActionError(null);
    const next = await runSnapshotCommand("select_session_project", {
      projectId: projectId.length > 0 ? projectId : null,
    });
    if (next) {
      setConflictProjectPickerOpen(false);
      setActivePrompt(null);
      setComposerNotice("Project selection updated. Review your message and send again.");
    }
  };

  const handleTechnologyChoice = async (projectId: string, technology: string) => {
    setComposerError(null);
    const next = await runSnapshotCommand("set_project_technology_choice", {
      projectId,
      technology,
    });
    if (next) {
      setActivePrompt(null);
      setComposerNotice("Technology focus saved. Review your message and send again.");
    }
  };

  const handleClearTechnologyChoice = async (projectId: string) => {
    setComposerError(null);
    const next = await runSnapshotCommand("set_project_technology_choice", {
      projectId,
      technology: null,
    });
    if (next) {
      setActivePrompt(null);
      setComposerNotice("Technology focus cleared.");
    }
  };

  const handleAddCorrection = async (
    projectId: string,
    text: string,
    onSuccess?: () => void,
    onError?: (message: string) => void,
  ) => {
    const reportError = onError ?? ((message: string) => setConflictActionError(message));
    if (text.trim().length === 0) {
      reportError("Enter the corrected project fact.");
      return null;
    }
    setComposerError(null);
    setConflictActionError(null);
    const next = await runSnapshotCommand(
      "add_project_correction",
      { projectId, text },
      reportError,
    );
    if (next) {
      if (onSuccess) {
        onSuccess();
      }
      setConflictCorrectionOpen(false);
      setConflictCorrectionText("");
      setContextCorrectionText("");
      setActivePrompt(null);
      setComposerNotice(
        "Project fact corrected for this session. The original résumé source is preserved; Undo is available.",
      );
    }
    return next;
  };

  const handleUndoCorrection = async (correctionId: string) => {
    setComposerError(null);
    setConflictActionError(null);
    const next = await runSnapshotCommand("undo_project_correction", { correctionId });
    if (next) {
      setActivePrompt(null);
      setComposerNotice("Correction undone. The original résumé fact applies again.");
    }
  };

  const handleAcknowledgeConflict = async (fingerprint: string) => {
    setComposerError(null);
    setConflictActionError(null);
    const next = await runSnapshotCommand(
      "acknowledge_grounding_conflict",
      { fingerprint },
      (message) => setConflictActionError(message),
    );
    if (next) {
      setActivePrompt(null);
      setComposerNotice(
        "Conflict acknowledged. Both sources will be included; clarify in your message before sending.",
      );
    }
  };

  const handleSavePromptNote = async (questionId: string) => {
    if (promptNoteSaving) {
      return;
    }
    if (promptNoteDraft.trim().length === 0) {
      setComposerError("Enter a short note.");
      return;
    }
    setPromptNoteSaving(true);
    setComposerError(null);
    try {
      const next = await runSnapshotCommand("save_i_said", {
        questionId,
        text: promptNoteDraft,
      });
      if (next) {
        setPromptNoteDraft("");
        setActivePrompt(null);
        setComposerNotice("I said note saved locally. Review your message and send again.");
      }
    } finally {
      setPromptNoteSaving(false);
    }
  };

  const handleStartScopeWidening = async () => {
    setComposerError(null);
    try {
      const documents = await invoke<SessionReviewDocuments>("get_session_review_documents", {
        sessionId: snapshotRef.current.sessionId,
      });
      setReviewDocs(documents);
      setReviewResumeChecked(false);
      setReviewJdChecked(false);
      setReviewError(null);
      setReviewDialogOpen(true);
    } catch (error: unknown) {
      setComposerError(
        errorText(error, "The reviewed documents could not be opened for review."),
      );
    }
  };

  const handleWidenScope = async () => {
    if (reviewBusy) {
      return;
    }
    setReviewBusy(true);
    setReviewError(null);
    try {
      const next = await invoke<SessionSnapshot>("widen_session_scope", {
        sessionId: snapshotRef.current.sessionId,
        resumeReviewed: reviewResumeChecked,
        jobDescriptionReviewed: reviewJdChecked,
        baseRevision: snapshotRef.current.revision,
      });
      applySnapshot(next);
      setReviewDialogOpen(false);
      setActivePrompt(null);
      setComposerNotice(
        "Scope changed to Interview context. Future answer requests include the reviewed résumé and job description. Review your message and send again.",
      );
    } catch (error: unknown) {
      setReviewError(errorText(error, "The scope could not be changed."));
    } finally {
      setReviewBusy(false);
    }
  };

  const handleResponseModeChange = async (mode: ResponseMode) => {
    setComposerError(null);
    await runSnapshotCommand("set_response_override", { mode });
  };

  const handleLanguageSelect = async (value: string) => {
    setComposerError(null);
    if (value === "custom") {
      setCustomLanguageMode(true);
      setCustomLanguageDraft(snapshotRef.current.codeLanguagePreference ?? "");
      return;
    }
    setCustomLanguageMode(false);
    const language = value === "auto" ? null : value;
    await runSnapshotCommand("set_session_language", { language });
  };

  const handleSaveCustomLanguage = async () => {
    const value = customLanguageDraft.trim();
    setComposerError(null);
    const next = await runSnapshotCommand("set_session_language", {
      language: value.length > 0 ? value : null,
    });
    if (next) {
      setCustomLanguageMode(false);
    }
  };

  const handlePreferLowLatency = async (enabled: boolean) => {
    setComposerError(null);
    await runSnapshotCommand("set_prefer_low_latency", { enabled });
  };

  const handleGeminiThinking = async (setting: GeminiThinkingSetting) => {
    setComposerError(null);
    await runSnapshotCommand("set_gemini_thinking", { setting });
  };

  const handleUseCode = useCallback(
    (
      questionId: string,
      attemptId: string,
      blockIndex: number,
      language: string | null,
      code: string,
    ) => {
      setLinkedCode({ questionId, attemptId, blockIndex, language, code });
      setComposerError(null);
      setComposerNotice(
        "Code selected for the next draft. Selecting it authorizes reference to that snippet only.",
      );
      composerRef.current?.focus();
    },
    [],
  );

  const handleEditQuestion = (question: QuestionRecord) => {
    setDraft(question.text);
    setLinkedCode(null);
    setComposerError(null);
    setActivePrompt(null);
    setComposerNotice("Editing the question. Sending creates a new question.");
    window.setTimeout(() => composerRef.current?.focus(), 0);
  };

  const handleJumpToLatest = () => {
    const element = scrollRef.current;
    if (!element) {
      return;
    }
    nearBottomRef.current = true;
    setShowJump(false);
    element.scrollTop = element.scrollHeight;
  };

  const handleShowEarlierQuestions = () => {
    const element = scrollRef.current;
    if (element) {
      showEarlierPreserveRef.current = {
        height: element.scrollHeight,
        top: element.scrollTop,
      };
    }
    setVisibleQuestionCount((value) => value + 40);
  };

  const visibleQuestions =
    snapshot.questions.length > visibleQuestionCount
      ? snapshot.questions.slice(snapshot.questions.length - visibleQuestionCount)
      : snapshot.questions;
  const hiddenQuestionCount = snapshot.questions.length - visibleQuestions.length;

  const listening = snapshot.listening;
  const automation = listening.automation;
  const listeningActive = currentListeningActive;
  const autoSendToggleDisabled =
    ending ||
    listeningActionBusy ||
    (!automation.autoSend && !automation.canEnableAutoSend);
  const autoSendDisabledReason = automation.autoSend
    ? null
    : listening.manualMode
      ? "Auto-send is unavailable in a manual chat session."
      : !listening.deepgramConfigured
        ? "Save a Deepgram key before using Auto-send."
        : !listening.selectedSourceId
          ? "Choose an active audio source before enabling Auto-send."
          : !automation.canEnableAutoSend
            ? "Start listening before enabling Auto-send."
            : null;
  let startListeningDisabledReason: string | null = null;
  if (listening.manualMode) {
    startListeningDisabledReason =
      "Manual chat was selected for this session; listening is unavailable.";
  } else if (!listening.deepgramConfigured) {
    startListeningDisabledReason =
      "No Deepgram key is saved for this profile. End the session and add one to use listening.";
  } else if (!listening.selectedSourceId) {
    startListeningDisabledReason =
      "Choose a call application or output device in Context & settings before starting listening.";
  }

  const activeLookup = findActiveAttempt(snapshot);
  const activeAttempt = activeLookup?.attempt ?? null;
  const lastAttempt = findLastAttempt(snapshot);
  let statusText = "Ready";
  if (aborting && snapshot.activeAttemptId) {
    statusText = "Stopping…";
  } else if (activeAttempt) {
    statusText =
      activeAttempt.status === "streaming" || activeAttempt.text.length > 0
        ? "Streaming"
        : "Starting";
  } else if (lastAttempt) {
    if (lastAttempt.status === "stopped") {
      statusText = "Stopped";
    } else if (lastAttempt.status === "failed") {
      statusText = "Failed";
    } else if (lastAttempt.status === "incomplete") {
      statusText = "Incomplete";
    }
  }

  const codingType =
    snapshot.interviewType === "coding" || snapshot.interviewType === "technical";
  const languagePref = snapshot.codeLanguagePreference;
  const languageIsStandard =
    languagePref !== null && STANDARD_LANGUAGES.includes(languagePref);
  const languageSelectValue =
    languagePref === null
      ? "auto"
      : languageIsStandard
        ? languagePref
        : "custom";
  const selectedLanguageValue = customLanguageMode ? "custom" : languageSelectValue;
  const showCustomLanguage =
    customLanguageMode || languageSelectValue === "custom";
  const conflict: GroundingConflict | null =
    (activePrompt && activePrompt.kind === "conflict" ? activePrompt.conflict : null) ??
    snapshot.groundingConflict;
  const nonConflictPrompt =
    activePrompt && activePrompt.kind !== "conflict" ? activePrompt : null;
  const promptNoteQuestionId = nonConflictPrompt?.noteQuestionId ?? null;
  const conflictAcknowledged = conflict?.acknowledged ?? false;

  return (
    <div className="session-shell">
      <header className="session-header">
        <div className="session-header-meta">
          <span className="session-header-item">{providerLabel(snapshot.provider)}</span>
          <span className="session-header-item session-model-name" title={snapshot.model.id}>
            {snapshot.model.name}
          </span>
          <span className="session-header-item">
            {interviewTypeLabel(snapshot.interviewType)}
          </span>
          <span className="session-header-item session-status" role="status">
            {statusText}
          </span>
        </div>
        <div className="session-listening" role="group" aria-label="Listening controls">
          <div className="listening-status" role="status">
            <span
              className={`listening-indicator is-${listening.state}`}
              aria-hidden="true"
            />
            <span className="listening-state">{listeningStateLabel(listening.state)}</span>
            <span
              className={`automation-status-label${
                automation.status === "paused_for_review" ? " is-paused" : ""
              }`}
            >
              {automationStatusLabel(automation)}
            </span>
            <span className="listening-source">
              {listening.source ? listening.source.name : "No audio source selected"}
            </span>
            <span
              className="audio-level"
              role="meter"
              aria-label="Audio input level"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(listening.audioLevel * 100)}
            >
              <span
                className="audio-level-fill"
                style={{ width: `${Math.round(listening.audioLevel * 100)}%` }}
              />
            </span>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={automation.autoSend}
            aria-label="Auto-send"
            className={`auto-send-switch${automation.autoSend ? " is-on" : ""}`}
            disabled={autoSendToggleDisabled}
            title={
              autoSendDisabledReason ??
              "With Auto-send on, only speech that starts after arming can be considered for automatic dispatch."
            }
            onClick={() => {
              void handleAutoSendToggle();
            }}
          >
            Auto-send {automation.autoSend ? "on" : "off"}
          </button>
          {listeningActive ? (
            <button
              type="button"
              className="secondary-button listening-button is-stop"
              disabled={ending}
              onClick={() => {
                void handleStopListening();
              }}
            >
              {listeningActionBusy ? "Stopping..." : "Stop listening"}
            </button>
          ) : (
            <button
              type="button"
              className="primary-button listening-button"
              disabled={ending || listeningActionBusy || startListeningDisabledReason !== null}
              title={startListeningDisabledReason ?? "Start Deepgram transcription"}
              onClick={() => {
                void handleStartListening();
              }}
            >
              {listeningActionBusy ? "Starting..." : "Start listening"}
            </button>
          )}
        </div>
        <button
          type="button"
          className="secondary-button session-end-button"
          disabled={ending}
          onClick={() => {
            void handleEndSession();
          }}
        >
          {ending ? "Ending..." : "End Session"}
        </button>
      </header>

      {startListeningDisabledReason && !listeningActive ? (
        <p className="listening-header-note" role="note">
          {startListeningDisabledReason}
        </p>
      ) : null}

      <details className="session-context-panel">
        <summary>Context &amp; settings</summary>
        <div className="session-context-body">
          <p className="setup-note">
            Profile: <strong>{snapshot.profileDisplayName}</strong> · Scope:{" "}
            <strong>{scopeLabel(snapshot.contextScope)}</strong> · Spoken language:{" "}
            <strong>{snapshot.spokenLanguage}</strong>
          </p>
          <div className="session-setting-block audio-source-block">
            <span className="field-label">Audio source for listening</span>
            <p className="setup-note">
              Choose a call application to capture with native process loopback, or explicitly
              choose an output device for shared-mode system loopback. The microphone is never
              used, and playback stays audible. Browser capture can include several tabs; system
              output can include music, notifications, echoes, or other calls. Headphones are
              recommended.
            </p>
            <p className="setup-note">
              While listening is active, Deepgram receives audio from the selected source plus
              the chosen language settings. The reviewed résumé, job description, and local
              glossary are never sent to Deepgram. With Auto-send off, no classification runs
              and every final transcript becomes a manual review draft. With Auto-send on, speech
              that starts after arming can trigger one answer automatically after the pause
              guard; held speech stays in review.
            </p>
            {sourceCatalogLoading ? (
              <p className="setup-note" role="status">
                Loading audio sources…
              </p>
            ) : null}
            {sourceCatalogError ? (
              <p className="form-error" role="alert">
                {sourceCatalogError}
              </p>
            ) : null}
            {sourceCatalog ? (
              <>
                {!sourceCatalog.processCaptureSupported && sourceCatalog.processCaptureReason ? (
                  <p className="setup-note" role="note">
                    Per-app capture unavailable: {sourceCatalog.processCaptureReason}
                  </p>
                ) : null}
                {!sourceCatalog.outputCaptureSupported && sourceCatalog.outputCaptureReason ? (
                  <p className="setup-note" role="note">
                    Output device capture unavailable: {sourceCatalog.outputCaptureReason}
                  </p>
                ) : null}
                <div className="audio-source-list" role="radiogroup" aria-label="Call applications">
                  <span className="audio-source-list-title">Call applications</span>
                  {sourceCatalog.apps.length === 0 ? (
                    <p className="setup-note">
                      {sourceCatalog.processCaptureSupported
                        ? "No running windowed applications are available."
                        : "Per-app capture is disabled on this system."}
                    </p>
                  ) : (
                    sourceCatalog.apps.map((source) => {
                      const selected = listening.selectedSourceId === source.id;
                      const disabled =
                        !sourceCatalog.processCaptureSupported ||
                        listeningActive ||
                        sourceSelectingId !== null;
                      return (
                        <button
                          key={source.id}
                          type="button"
                          role="radio"
                          aria-checked={selected}
                          className={`audio-source-option${selected ? " is-selected" : ""}`}
                          disabled={disabled}
                          onClick={() => {
                            void handleSelectAudioSource(source.id);
                          }}
                        >
                          <span className="audio-source-name">
                            {source.name}
                            {source.isCallApp ? (
                              <span className="audio-source-badge">Call app</span>
                            ) : null}
                          </span>
                          {source.detail ? (
                            <span className="audio-source-detail">{source.detail}</span>
                          ) : null}
                        </button>
                      );
                    })
                  )}
                </div>
                <div className="audio-source-list" role="radiogroup" aria-label="Output devices">
                  <span className="audio-source-list-title">Output devices</span>
                  {sourceCatalog.devices.length === 0 ? (
                    <p className="setup-note">No active output devices are available.</p>
                  ) : (
                    sourceCatalog.devices.map((source) => {
                      const selected = listening.selectedSourceId === source.id;
                      const disabled =
                        !sourceCatalog.outputCaptureSupported ||
                        listeningActive ||
                        sourceSelectingId !== null;
                      return (
                        <button
                          key={source.id}
                          type="button"
                          role="radio"
                          aria-checked={selected}
                          className={`audio-source-option${selected ? " is-selected" : ""}`}
                          disabled={disabled}
                          onClick={() => {
                            void handleSelectAudioSource(source.id);
                          }}
                        >
                          <span className="audio-source-name">{source.name}</span>
                          {source.detail ? (
                            <span className="audio-source-detail">{source.detail}</span>
                          ) : null}
                        </button>
                      );
                    })
                  )}
                </div>
                {listeningActive ? (
                  <p className="setup-note">
                    Stop listening before changing the audio source.
                  </p>
                ) : null}
              </>
            ) : null}
            <button
              type="button"
              className="text-button"
              disabled={sourceCatalogLoading || sourceSelectingId !== null}
              onClick={() => {
                setSourceCatalogLoading(true);
                setSourceCatalogError(null);
                void invoke<AudioSourceCatalog>("list_audio_sources")
                  .then((catalog) => {
                    setSourceCatalog(catalog);
                  })
                  .catch(() => {
                    setSourceCatalogError("The audio source list could not be loaded.");
                  })
                  .finally(() => {
                    setSourceCatalogLoading(false);
                  });
              }}
            >
              Refresh audio sources
            </button>
          </div>
          <div className="session-setting-block detector-settings-block">
            <span className="field-label">Speech detection and Auto-send</span>
            <p className="setup-note">
              Current mode: <strong>{detectorModeLabel(automation.mode)}</strong> · detector model{" "}
              <strong>{automation.detectorModel}</strong> · thresholds{" "}
              {automation.thresholds.intent.toFixed(2)} /{" "}
              {automation.thresholds.complete.toFixed(2)} /{" "}
              {automation.thresholds.reference.toFixed(2)} (intent / completion / reference).
              Changing mode or settings invalidates existing automatic work, requires fresh
              speech, and never releases held drafts.
            </p>
            <label className="field-label" htmlFor="session-detector-mode">
              Detector mode
              <select
                id="session-detector-mode"
                className="text-input select-input"
                value={detectorModeDraft}
                onChange={(event) => {
                  const nextMode = event.currentTarget.value as DetectorMode;
                  setDetectorModeDraft(nextMode);
                  if (nextMode === "local_only") {
                    setDetectorOptInDraft(false);
                    setDetectorShortPauseDraft(false);
                  } else if (nextMode === "google_decisions") {
                    setDetectorShortPauseDraft(false);
                  }
                }}
              >
                <option value="local_only">Local only</option>
                <option value="hybrid">Hybrid</option>
                <option value="google_decisions">Google Decisions</option>
              </select>
            </label>
            {detectorModeDraft !== "local_only" ? (
              <>
                <div className="data-flow-note">
                  <strong>Google Decisions data flow:</strong> With Auto-send on and active
                  listening, eligible chat text, saved I said… notes, completed suggestions,
                  pending speech and the latest speech can be sent to Google Decisions. That can
                  include earlier OpenRouter replies and personal details repeated in chat.
                  Original résumé/JD documents, project indexes, keys, raw audio and images are
                  not sent. Failures hold speech for review and never fall back to local approval.
                </div>
                <label className="review-check">
                  <input
                    type="checkbox"
                    checked={detectorOptInDraft}
                    onChange={(event) =>
                      setDetectorOptInDraft(event.currentTarget.checked)
                    }
                  />
                  I explicitly opt in to sending eligible chat text to Google Decisions
                </label>
              </>
            ) : null}
            <label className="field-label" htmlFor="session-detector-model">
              Gemini Decision model (independent of answer model)
              <input
                id="session-detector-model"
                className="text-input"
                type="text"
                list="session-detector-model-options"
                value={detectorModelDraft}
                maxLength={80}
                onChange={(event) => setDetectorModelDraft(event.currentTarget.value)}
              />
              <datalist id="session-detector-model-options">
                <option value="gemini-decision-1" />
                <option value="gemini-decision-2" />
              </datalist>
            </label>
            <label className="review-check">
              <input
                type="checkbox"
                checked={detectorShortPauseDraft && detectorModeDraft !== "google_decisions"}
                disabled={detectorModeDraft === "google_decisions"}
                onChange={(event) =>
                  setDetectorShortPauseDraft(event.currentTarget.checked)
                }
              />
              Short pause for simple questions (40 ms fast-rule guard in Local only or Hybrid)
            </label>
            {!automation.googleKeyConfigured && detectorModeDraft !== "local_only" ? (
              <p className="setup-warning" role="note">
                No Gemini key is saved for Google Decisions. Google routes will hold speech for
                review; Local only is available without a Gemini key.
              </p>
            ) : null}
            <button
              type="button"
              className="secondary-button"
              disabled={sending || listeningActionBusy}
              onClick={() => {
                void handleApplyDetectorSettings({
                  mode: detectorModeDraft,
                  model: detectorModelDraft,
                  googleOptIn:
                    detectorModeDraft === "local_only" ? false : detectorOptInDraft,
                  shortPause:
                    detectorModeDraft === "google_decisions"
                      ? false
                      : detectorShortPauseDraft,
                });
              }}
            >
              Apply detection settings
            </button>
          </div>
          <div className="session-context-row">
            <span className="setup-note">
              Model: <strong>{snapshot.model.name}</strong> ({snapshot.model.id})
            </span>
            <button
              type="button"
              className="secondary-button session-small-button"
              onClick={() => setModelDialogOpen(true)}
            >
              Change model
            </button>
          </div>
          {snapshot.projects.length > 0 ? (
            <div className="session-context-row">
              <label className="field-label" htmlFor="session-project-select">
                Project
                <select
                  id="session-project-select"
                  className="text-input select-input"
                  value={snapshot.selectedProjectId ?? ""}
                  onChange={(event) => {
                    void handleProjectChange(event.currentTarget.value);
                  }}
                >
                  <option value="">No project selected</option>
                  {snapshot.projects.map((project) => (
                    <option key={project.id} value={project.id}>
                      {project.name}
                      {project.dates ? ` (${project.dates})` : ""}
                      {project.technologies.length > 0
                        ? ` · ${project.technologies.join(", ")}`
                        : ""}
                    </option>
                  ))}
                </select>
              </label>
              {snapshot.selectedProjectTechnology && snapshot.selectedProjectId ? (
                <div className="session-technology-focus">
                  <span className="setup-note">
                    Technology focus: <strong>{snapshot.selectedProjectTechnology}</strong>
                  </span>
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => {
                      if (snapshot.selectedProjectId) {
                        void handleClearTechnologyChoice(snapshot.selectedProjectId);
                      }
                    }}
                  >
                    Clear
                  </button>
                </div>
              ) : null}
            </div>
          ) : null}
          {snapshot.selectedProjectId ? (
            <form
              className="session-correction-form"
              data-escape-owner
              onSubmit={(event) => {
                event.preventDefault();
                const selectedProjectId = snapshot.selectedProjectId;
                if (selectedProjectId) {
                  void handleAddCorrection(
                    selectedProjectId,
                    contextCorrectionText,
                    undefined,
                    (message) => setComposerError(message),
                  );
                }
              }}
            >
              <label className="field-label" htmlFor="session-context-correction">
                Correct selected project fact (session only; original source preserved)
              </label>
              <div className="session-inline-form">
                <input
                  id="session-context-correction"
                  className="text-input"
                  type="text"
                  value={contextCorrectionText}
                  onChange={(event) => setContextCorrectionText(event.currentTarget.value)}
                  placeholder="e.g., Used MySQL for this project"
                  disabled={sending}
                  onKeyDown={(event) => {
                    if (event.key === "Escape") {
                      event.preventDefault();
                      event.stopPropagation();
                      setContextCorrectionText("");
                      event.currentTarget.blur();
                    }
                  }}
                />
                <button
                  type="submit"
                  className="secondary-button"
                  disabled={contextCorrectionText.trim().length === 0}
                >
                  Save correction
                </button>
              </div>
            </form>
          ) : null}
          {snapshot.corrections.length > 0 ? (
            <ul className="session-correction-list" aria-label="Project corrections">
              {snapshot.corrections.map((correction) => (
                <li key={correction.id} className="session-correction-item">
                  <div>
                    <span className="said-label">Correction · {correction.projectName}</span>
                    <p className="setup-note">{correction.text}</p>
                    <details className="source-ref">
                      <summary>Original résumé passage</summary>
                      <pre className="source-passage">{correction.originalPassage}</pre>
                    </details>
                  </div>
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => {
                      void handleUndoCorrection(correction.id);
                    }}
                  >
                    Undo
                  </button>
                </li>
              ))}
            </ul>
          ) : null}
          {snapshot.provider === "openrouter" ? (
            <div className="session-setting-block">
              <label className="review-check">
                <input
                  type="checkbox"
                  checked={snapshot.preferLowLatency}
                  onChange={(event) => {
                    void handlePreferLowLatency(event.currentTarget.checked);
                  }}
                />
                Prefer low latency for OpenRouter requests
              </label>
              <p className="setup-note">
                When enabled, OpenRouter receives provider.sort set to latency. Routing can
                change price and endpoint; a preference is not a speed guarantee.
              </p>
            </div>
          ) : null}
          {snapshot.provider === "gemini" && snapshot.geminiThinkingSupported ? (
            <div className="session-setting-block">
              <label className="field-label" htmlFor="session-gemini-thinking">
                Reasoning setting
                <select
                  id="session-gemini-thinking"
                  className="text-input select-input"
                  value={snapshot.geminiThinking}
                  onChange={(event) => {
                    void handleGeminiThinking(
                      event.currentTarget.value as GeminiThinkingSetting,
                    );
                  }}
                >
                  <option value="provider_default">Provider default</option>
                  <option value="low">Lower reasoning (low)</option>
                </select>
              </label>
              <p className="setup-note">
                Provider default is kept for coding. Lower reasoning may reduce answer
                quality and can change speed. The chosen setting stays stable for comparisons
                unless you change it.
              </p>
            </div>
          ) : null}
          <p className="setup-note">
            Session memory: {formatBytes(snapshot.memory.usedBytes)} of{" "}
            {formatBytes(snapshot.memory.limitBytes)} in RAM. Ending the session releases
            documents, answers, notes, drafts and keys held in memory.
          </p>
          <p className="setup-note">
            Answer requests go to {providerLabel(snapshot.provider)} with interview type,
            answer settings, scoped history and current question
            {snapshot.contextScope === "interview_context"
              ? ", plus the reviewed résumé and job description, corrections and notes."
              : "; Problem only omits résumé, job description, personal facts and notes."}
          </p>
        </div>
      </details>

      {snapshot.memory.warning ? (
        <div className="session-memory-warning" role="alert">
          <span>
            {snapshot.memory.exceeded
              ? "The session reached its in-memory limit. Existing text is preserved; end the session to release memory."
              : "Session memory is near its in-memory limit. Existing text is preserved; end the session to release memory."}
          </span>
          <button
            type="button"
            className="text-button"
            disabled={ending}
            onClick={() => {
              void handleEndSession();
            }}
          >
            End Session
          </button>
        </div>
      ) : null}

      <div className="session-body">
        <div
          className="session-scroll"
          ref={scrollRef}
          onScroll={updateScrollState}
          onDragOver={(event) => event.preventDefault()}
          onDrop={(event) => event.preventDefault()}
        >
          <div className="session-column">
            {snapshot.questions.length === 0 ? (
              <p className="session-empty">
                The session is active with listening and Auto-send off. Type a question and press
                Enter, or choose an audio source in Context &amp; settings and start listening.
                Transcripts stay in manual review until Auto-send is explicitly armed. The
                microphone is never used.
              </p>
            ) : null}
            {hiddenQuestionCount > 0 ? (
              <button
                type="button"
                className="text-button show-earlier-button"
                onClick={handleShowEarlierQuestions}
              >
                Show {hiddenQuestionCount} earlier question
                {hiddenQuestionCount === 1 ? "" : "s"}
              </button>
            ) : null}
            {visibleQuestions.map((question) => {
              const latestAttemptIndex = question.attempts.length - 1;
              const lastSuggestion = lastCompletedProviderAttemptBefore(
                snapshot.questions,
                question.id,
              );
              return (
                <article className="session-question" key={question.id}>
                  <div className="question-head">
                    <span className="reading-label">Question</span>
                    <span className="question-meta">
                      {question.id} · {question.topicId}
                      {question.replyToIds.length > 0
                        ? ` · replies to ${question.replyToIds.join(", ")}`
                        : ""}
                      {question.withdrawn ? " · Withdrawn" : ""}
                    </span>
                  </div>
                  <div className="question-text">{question.text}</div>

                  <div className="said-row">
                    {noteEditingQuestionId === question.id ? (
                      <form
                        className="said-editor"
                        data-escape-owner
                        onSubmit={(event) => {
                          event.preventDefault();
                          void handleSaveNote(question.id);
                        }}
                      >
                        <div className="said-editor-row">
                          <input
                            ref={noteInputRef}
                            className="text-input said-input"
                            type="text"
                            value={noteDraft}
                            onChange={(event) => {
                              setNoteDraft(event.currentTarget.value);
                              setNoteError(null);
                            }}
                            placeholder="Short note, e.g., MySQL"
                            aria-label={`I said note for ${question.id}`}
                            disabled={noteSaving}
                            maxLength={1000}
                            onKeyDown={(event) => {
                              if (event.nativeEvent.isComposing || event.keyCode === 229) {
                                if (event.key === "Enter") {
                                  event.preventDefault();
                                }
                                return;
                              }
                              if (event.key === "Escape") {
                                event.preventDefault();
                                event.stopPropagation();
                                closeNoteEditor();
                              }
                            }}
                          />
                          <button
                            type="submit"
                            className="primary-button primary-button-small"
                            disabled={noteSaving}
                          >
                            {noteSaving ? "Saving..." : "Save"}
                          </button>
                          <button
                            type="button"
                            className="text-button"
                            disabled={noteSaving}
                            onClick={closeNoteEditor}
                          >
                            Cancel
                          </button>
                        </div>
                        <p className="said-hint">
                          Saving updates this session&apos;s context locally without sending a
                          request. The note may be included in future eligible requests.
                        </p>
                      </form>
                    ) : question.note ? (
                      <div className="said-note">
                        <span className="said-label">I said · {question.id}</span>
                        <span className="said-text">{question.note.text}</span>
                        {question.note.source === "confirmed_suggestion" ? (
                          <span className="said-source">
                            confirmed from suggestion
                            {question.note.linkedAttemptId
                              ? ` ${question.note.linkedAttemptId}`
                              : ""}
                          </span>
                        ) : null}
                        <div className="said-actions">
                          <button
                            type="button"
                            className="text-button"
                            disabled={noteSaving}
                            onClick={() => openNoteEditor(question.id)}
                          >
                            Edit
                          </button>
                          <button
                            type="button"
                            className="text-button"
                            disabled={noteSaving}
                            onClick={() => {
                              void handleRemoveNote(question.id);
                            }}
                          >
                            Remove
                          </button>
                        </div>
                      </div>
                    ) : (
                      <button
                        type="button"
                        className="text-button said-trigger"
                        onClick={() => openNoteEditor(question.id)}
                      >
                        I said…
                      </button>
                    )}
                    {noteError && noteError.questionId === question.id ? (
                      <p className="form-error" role="alert">
                        {noteError.message}
                      </p>
                    ) : null}
                  </div>

                  {question.attempts.map((attempt, attemptIndex) => {
                    const isLatest = attemptIndex === latestAttemptIndex;
                    const isConfirmed =
                      question.note?.source === "confirmed_suggestion" &&
                      question.note.linkedAttemptId === attempt.id;
                    const retryRemaining = attempt.retryAvailableAtMs
                      ? Math.max(
                          0,
                          Math.ceil((attempt.retryAvailableAtMs - clockMs) / 1000),
                        )
                      : 0;
                    const canAct =
                      isLatest &&
                      !snapshot.activeAttemptId &&
                      (attempt.status === "stopped" ||
                        attempt.status === "failed" ||
                        attempt.status === "incomplete" ||
                        (attempt.status === "completed" && attempt.contextChanged));
                    const localLastSuggestion =
                      attempt.origin === "local_notice" ? lastSuggestion : null;
                    const trimmedClass =
                      highlightAttemptId === attempt.id ? " is-highlighted" : "";
                    return (
                      <section
                        id={`attempt-${attempt.id}`}
                        key={attempt.id}
                        className={`attempt-card status-${attempt.status}${trimmedClass}`}
                      >
                        <div className="attempt-head">
                          <span className="reading-label">
                            {attempt.origin === "local_notice"
                              ? "Local notice"
                              : "Suggested answer"}
                          </span>
                          <span className="attempt-meta">
                            {attempt.id} · {attemptStatusLabel(attempt.status)}
                            {attempt.modelName ? ` · ${attempt.modelName}` : ""}
                          </span>
                        </div>
                        <div className="attempt-badges">
                          {attempt.status === "starting" ||
                          attempt.status === "streaming" ? (
                            <span className="attempt-badge">Partial output</span>
                          ) : null}
                          {attempt.contextChanged ? (
                            <span className="attempt-badge">Context changed</span>
                          ) : null}
                          {attempt.responseMode !== "auto" ? (
                            <span className="attempt-badge">
                              Format: {RESPONSE_MODE_LABELS[attempt.responseMode]}
                            </span>
                          ) : null}
                          {attempt.origin === "local_notice" ? (
                            <span className="attempt-badge">No provider request</span>
                          ) : null}
                          {attempt.status === "completed" &&
                          attempt.origin === "provider" ? (
                            <span className="attempt-badge">Completed suggestion</span>
                          ) : null}
                        </div>
                        {attempt.text.length > 0 ? (
                          <AnswerMarkdown
                            text={attempt.text}
                            completed={
                              attempt.status === "completed" &&
                              attempt.origin === "provider"
                            }
                            questionId={question.id}
                            attemptId={attempt.id}
                            onUseCode={handleUseCode}
                          />
                        ) : attempt.status === "starting" ||
                          attempt.status === "streaming" ? (
                          <p className="attempt-waiting" role="status">
                            Waiting for visible text…
                          </p>
                        ) : null}
                        {attempt.message ? (
                          <p
                            className="attempt-message"
                            role={attempt.status === "failed" ? "alert" : "status"}
                          >
                            {attempt.message}
                          </p>
                        ) : null}
                        {attempt.sources.length > 0 ? (
                          <div className="attempt-sources" aria-label="Sources">
                            {attempt.sources.map((source, sourceIndex) => (
                              <details
                                className="source-ref"
                                key={`${source.id}-${sourceIndex}`}
                              >
                                <summary>{source.label}</summary>
                                <pre className="source-passage">{source.exactText}</pre>
                              </details>
                            ))}
                          </div>
                        ) : null}
                        <div className="attempt-actions">
                          {attempt.status === "completed" &&
                          attempt.origin === "provider" ? (
                            isConfirmed ? (
                              <span className="said-confirmed">
                                Used as I said · {question.id}
                              </span>
                            ) : (
                              <button
                                type="button"
                                className="text-button"
                                disabled={confirmingAttemptId !== null}
                                onClick={() => {
                                  void handleConfirmAnswer(question.id, attempt.id);
                                }}
                              >
                                {confirmingAttemptId === attempt.id
                                  ? "Saving..."
                                  : "I used this answer"}
                              </button>
                            )
                          ) : null}
                          {localLastSuggestion ? (
                            <button
                              type="button"
                              className="text-button"
                              onClick={() => setHighlightAttemptId(localLastSuggestion.id)}
                            >
                              Show last suggestion
                            </button>
                          ) : null}
                          {canAct ? (
                            <>
                              <button
                                type="button"
                                className="secondary-button attempt-action-button"
                                disabled={
                                  retryRemaining > 0 || Boolean(snapshot.activeAttemptId) || sending
                                }
                                onClick={() => {
                                  void handleRetry(question.id);
                                }}
                              >
                                {attempt.status === "completed" && attempt.contextChanged
                                  ? retryRemaining > 0
                                    ? `Regenerate in ${retryRemaining}s`
                                    : "Regenerate"
                                  : retryRemaining > 0
                                    ? `Retry in ${retryRemaining}s`
                                    : "Retry"}
                              </button>
                              <button
                                type="button"
                                className="text-button"
                                onClick={() => handleEditQuestion(question)}
                              >
                                Edit
                              </button>
                              {(attempt.status === "failed" ||
                                attempt.status === "incomplete") &&
                              attempt.errorCode !== "memory_limit" ? (
                                <button
                                  type="button"
                                  className="text-button"
                                  onClick={() => setModelDialogOpen(true)}
                                >
                                  Choose another model
                                </button>
                              ) : null}
                            </>
                          ) : null}
                        </div>
                      </section>
                    );
                  })}
                </article>
              );
            })}
          </div>
        </div>
        {showJump ? (
          <button
            type="button"
            className="jump-to-latest"
            onClick={handleJumpToLatest}
          >
            Jump to latest
          </button>
        ) : null}
      </div>

      <section className="speech-review-panel" aria-label="Speech transcript manual review">
        <div className="speech-review-head">
          <span className="reading-label">
            Speech transcripts · {automationStatusLabel(automation)}
          </span>
          <span className="speech-review-note">
            {automation.autoSend
              ? "Auto-send is armed. Only speech that starts after arming can be dispatched after the pause guard; blocked, incomplete, low-confidence or unavailable detection stays here for review. Use Send, Edit, Clear, or Combine with typed text."
              : "Auto-send is off, so no classification runs. Final transcripts stay here as private review drafts unless you Send, Edit, Clear, or Combine them."}
          </span>
        </div>
        {automation.lastHoldReason ? (
          <p className="listening-hold-reason" role="status">
            Hold reason: {automation.lastHoldReason}
          </p>
        ) : null}
        {automation.queued ? (
          <div className="automation-queued" role="status">
            <div>
              <span className="reading-label">Queued automatic question · {automation.queued.id}</span>
              <p className="setup-note">{automation.queued.reason}</p>
              <p className="speech-draft-text">{automation.queued.text}</p>
            </div>
            <div className="speech-draft-actions">
              <button
                type="button"
                className="secondary-button"
                disabled={sending}
                onClick={() => {
                  void handleSendQueued();
                }}
              >
                {snapshot.activeAttemptId
                  ? "Stop current and send this"
                  : "Send this queued question"}
              </button>
              <button
                type="button"
                className="text-button"
                disabled={sending}
                onClick={() => {
                  void handleCancelQueued();
                }}
              >
                Cancel queued
              </button>
            </div>
          </div>
        ) : null}
        {listening.gap ? (
          <p className="listening-gap-notice" role="status">
            Audio gap marked: some speech may be missing, and fragments are not joined across a
            gap.
          </p>
        ) : null}
        {listening.state === "starting" ? (
          <p className="setup-note" role="status">
            Connecting to Deepgram and waiting for the selected audio source…
          </p>
        ) : null}
        {listening.state === "reconnecting" ? (
          <p className="setup-note" role="status">
            Reconnecting to Deepgram. Unfinished speech was held for manual review and audio is
            not replayed.
          </p>
        ) : null}
        {listening.state === "listening" && !listening.liveTurn ? (
          <p className="setup-note" role="status">
            Listening to {listening.source?.name ?? "the selected source"}… waiting for speech.
          </p>
        ) : null}
        {listening.error ? (
          <div className="listening-error" role="alert">
            <span>{listening.error.message}</span>
            {listening.error.retryable &&
            !listeningActive &&
            !listening.manualMode &&
            listening.deepgramConfigured &&
            listening.selectedSourceId ? (
              <button
                type="button"
                className="text-button"
                disabled={listeningActionBusy}
                onClick={() => {
                  void handleStartListening();
                }}
              >
                Retry listening
              </button>
            ) : null}
          </div>
        ) : null}
        {automation.pendingSpeech.length > 0 ? (
          <div className="speech-pending-group" role="status">
            <span className="reading-label">Pending speech · waiting for continuation</span>
            {automation.pendingSpeech.map((fragment, index) => (
              <p className="setup-note" key={`${index}-${fragment}`}>
                {fragment}
              </p>
            ))}
          </div>
        ) : null}
        {listening.liveTurn ? (
          <div className="speech-live-turn" role="status">
            <div className="speech-live-head">
              <span className="reading-label">Live transcript</span>
              <span className="speech-draft-meta">
                Turn {listening.liveTurn.turnIndex + 1} · interim ·{" "}
                {automation.autoSend
                  ? automationStatusLabel(automation)
                  : "Listening only"}
              </span>
            </div>
            <p className="speech-live-text">
              {listening.liveTurn.transcript.trim().length > 0
                ? listening.liveTurn.transcript
                : "Waiting for words…"}
            </p>
            {listening.state === "listening" &&
            listening.liveTurn.transcript.trim().length > 0 ? (
              <div className="speech-draft-actions">
                <button
                  type="button"
                  className="secondary-button session-small-button"
                  disabled={
                    sending ||
                    automation.forceEndPending ||
                    Boolean(snapshot.activeAttemptId)
                  }
                  title={
                    snapshot.activeAttemptId
                      ? "Abort the current answer before using Send now."
                      : "Reserve this turn for manual use, force the turn end once, and send its visible transcript."
                  }
                  onClick={() => {
                    void handleSendNow();
                  }}
                >
                  {automation.forceEndPending ? "Finishing turn…" : "Send now"}
                </button>
                <span className="said-hint">
                  Send now bypasses detection, reserves this turn for manual use, and never
                  inherits an eager automatic approval.
                </span>
              </div>
            ) : null}
          </div>
        ) : null}
        {listening.drafts.length === 0 &&
        !listening.liveTurn &&
        listening.state === "off" &&
        !listening.error ? (
          <p className="setup-note">
            Listening is off. Start listening to create speech drafts for manual review.
          </p>
        ) : null}
        {listening.drafts.map((draft) => {
          const isEditing = editingDraftId === draft.id;
          const busy = draftBusyId === draft.id;
          const segments = draftTextSegments(draft.text, draft.suggestions);
          return (
            <article className="speech-draft" key={draft.id}>
              <div className="speech-draft-head">
                <span className="reading-label">
                  {draft.id} · {speechDraftOriginLabel(draft.origin)}
                </span>
                <span className="speech-draft-badges">
                  {draft.edited ? <span className="attempt-badge">Edited</span> : null}
                  {draft.held ? <span className="attempt-badge">Held for review</span> : null}
                  {draft.gap ? <span className="attempt-badge">Audio gap</span> : null}
                </span>
              </div>
              {isEditing ? (
                <form
                  className="speech-draft-editor"
                  data-escape-owner
                  onSubmit={(event) => {
                    event.preventDefault();
                    void handleSaveDraft(draft.id);
                  }}
                >
                  <textarea
                    className="text-input speech-draft-input"
                    value={draftEditText}
                    rows={3}
                    aria-label={`Edit speech draft ${draft.id}`}
                    disabled={busy}
                    onChange={(event) => {
                      setDraftEditText(event.currentTarget.value);
                      setDraftError(null);
                    }}
                    onKeyDown={(event) => {
                      if (event.nativeEvent.isComposing || event.keyCode === 229) {
                        return;
                      }
                      if (event.key === "Escape") {
                        event.preventDefault();
                        event.stopPropagation();
                        closeDraftEditor();
                      }
                    }}
                  />
                  <div className="speech-draft-actions">
                    <button
                      type="submit"
                      className="primary-button primary-button-small"
                      disabled={busy}
                    >
                      {busy ? "Saving..." : "Save"}
                    </button>
                    <button
                      type="button"
                      className="text-button"
                      disabled={busy}
                      onClick={closeDraftEditor}
                    >
                      Cancel
                    </button>
                  </div>
                  <p className="said-hint">
                    Editing is local and sends no request. The edited draft stays out of requests
                    until you press Send.
                  </p>
                </form>
              ) : (
                <>
                  <p className="speech-draft-text">
                    {segments.map((segment, index) =>
                      segment.highlighted ? (
                        <mark className="glossary-mark" key={index}>
                          {segment.text}
                        </mark>
                      ) : (
                        <span key={index}>{segment.text}</span>
                      ),
                    )}
                  </p>
                  {draft.held || draft.heldReason ? (
                    <div className="speech-draft-hold">
                      <p className="setup-note">
                        {draft.heldReason ??
                          "This speech was held for review so it can never become eligible automatically."}
                      </p>
                      {draft.holdKind === "detection_unavailable" ||
                      draft.holdKind === "prerequisite" ? (
                        <div className="speech-draft-actions">
                          <button
                            type="button"
                            className="secondary-button session-small-button"
                            disabled={sending || listeningActionBusy}
                            onClick={() => {
                              setDetectorModeDraft("local_only");
                              setDetectorOptInDraft(false);
                              setDetectorShortPauseDraft(false);
                              void handleApplyDetectorSettings({
                                mode: "local_only",
                                model: automation.detectorModel,
                                googleOptIn: false,
                                shortPause: false,
                              });
                            }}
                          >
                            Switch to Local only
                          </button>
                          <span className="said-hint">
                            Google Decisions was unavailable. Send or edit this draft manually, or
                            switch to Local only for fresh speech. The held draft is not released
                            automatically.
                          </span>
                        </div>
                      ) : null}
                      {draft.mergeTargetQuestionId && draft.mergePreview ? (
                        <details className="source-ref">
                          <summary>Changed text for merge and regenerate</summary>
                          <pre className="source-passage">{draft.mergePreview}</pre>
                        </details>
                      ) : null}
                    </div>
                  ) : null}
                  {draft.referenceCandidates.length > 0 ? (
                    <div className="speech-reference-picker" role="group" aria-label={`Choose earlier questions for ${draft.id}`}>
                      <span className="said-label">Choose one or several earlier questions</span>
                      <div className="speech-reference-list">
                        {draft.referenceCandidates.map((candidate) => {
                          const selected = (selectedReferences[draft.id] ?? []).includes(
                            candidate.id,
                          );
                          return (
                            <label className="review-check" key={candidate.id}>
                              <input
                                type="checkbox"
                                checked={selected}
                                disabled={busy || draftBusyId !== null || sending}
                                onChange={(event) =>
                                  handleToggleReference(
                                    draft.id,
                                    candidate.id,
                                    event.currentTarget.checked,
                                  )
                                }
                              />
                              <span>
                                <strong>{candidate.id}</strong> · {candidate.preview}
                              </span>
                            </label>
                          );
                        })}
                      </div>
                    </div>
                  ) : null}
                  {draft.suggestions.length > 0 ? (
                    <div className="glossary-suggestions" aria-label="Wording suggestions">
                      {draft.suggestions.map((suggestion) => (
                        <div className="glossary-suggestion" key={suggestion.id}>
                          <span className="glossary-suggestion-text">
                            Heard &ldquo;{suggestion.heard}&rdquo;. {suggestion.reason}
                          </span>
                          <span className="glossary-alternatives">
                            {suggestion.alternatives.map((alternative) => (
                              <button
                                key={alternative}
                                type="button"
                                className="secondary-button session-small-button"
                                disabled={busy || draftBusyId !== null}
                                onClick={() => {
                                  void handleApplySuggestion(
                                    draft.id,
                                    suggestion.id,
                                    alternative,
                                  );
                                }}
                              >
                                Use {alternative}
                              </button>
                            ))}
                          </span>
                        </div>
                      ))}
                    </div>
                  ) : null}
                  <div className="speech-draft-actions">
                    <button
                      type="button"
                      className="primary-button primary-button-small"
                      disabled={
                        sending || Boolean(snapshot.activeAttemptId) || draftBusyId !== null
                      }
                      onClick={() => {
                        handleSendDraft(draft);
                      }}
                    >
                      {draft.origin === "stopped" ? "Send this" : "Send"}
                    </button>
                    {snapshot.activeAttemptId ? (
                      <button
                        type="button"
                        className="secondary-button session-small-button"
                        disabled={sending || draftBusyId !== null}
                        title="Retire the current stream, keep its partial text outside context, and send this draft now."
                        onClick={() => {
                          void submitQuestion(draft.text, false, draft.id, {
                            replaceCurrent: true,
                          });
                        }}
                      >
                        Abort and send
                      </button>
                    ) : null}
                    {draft.mergeTargetQuestionId && draft.mergePreview ? (
                      <button
                        type="button"
                        className="secondary-button session-small-button"
                        disabled={sending || draftBusyId !== null}
                        onClick={() => {
                          void handleMergeDraft(draft);
                        }}
                      >
                        Merge and regenerate
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="text-button"
                      disabled={busy || draftBusyId !== null}
                      onClick={() => openDraftEditor(draft)}
                    >
                      Edit
                    </button>
                    <button
                      type="button"
                      className="text-button"
                      disabled={busy || draftBusyId !== null}
                      onClick={() => {
                        void handleClearDraft(draft.id);
                      }}
                    >
                      {draft.origin === "stopped" ? "Discard" : "Clear"}
                    </button>
                    <button
                      type="button"
                      className="text-button"
                      disabled={busy || draftBusyId !== null || sending}
                      onClick={() => {
                        void handleCombineDraft(draft);
                      }}
                    >
                      Combine with typed text
                    </button>
                  </div>
                </>
              )}
              {draftError && draftError.draftId === draft.id ? (
                <p className="form-error" role="alert">
                  {draftError.message}
                </p>
              ) : null}
            </article>
          );
        })}
      </section>

      <div
        className="composer"
        onDragOver={(event) => event.preventDefault()}
        onDrop={(event) => event.preventDefault()}
      >
        {composerNotice ? (
          <p className="composer-notice" role="status">
            {composerNotice}
          </p>
        ) : null}
        {composerError ? (
          <div className="composer-error-block">
            <p className="form-error" role="alert">
              {composerError}
            </p>
            {/model/i.test(composerError) && !snapshot.activeAttemptId ? (
              <div className="composer-error-actions">
                <button
                  type="button"
                  className="text-button"
                  onClick={() => setModelDialogOpen(true)}
                >
                  Choose another model
                </button>
              </div>
            ) : null}
          </div>
        ) : null}

        {conflict ? (
          <div className="grounding-panel conflict-panel" role="status">
            <p className="grounding-title">
              <strong>Project fact conflict</strong>
            </p>
            {activePrompt?.kind === "conflict" ? (
              <p className="setup-note">{activePrompt.message}</p>
            ) : null}
            <div className="conflict-sources">
              <div>
                <span className="said-label">{conflict.resumeLabel}</span>
                <pre className="source-passage">{conflict.resumePassage}</pre>
              </div>
              <div>
                <span className="said-label">{conflict.noteLabel}</span>
                <p className="setup-note">{conflict.noteText}</p>
              </div>
            </div>
            <p className="setup-note">
              The résumé documents {conflict.documentedTechnology} for {conflict.projectName},
              while your I said note reports &ldquo;{conflict.noteText}&rdquo;. Use the note to
              interpret what you said, and resolve the disputed fact before sending.
            </p>
            {conflictAcknowledged ? (
              <div className="conflict-acknowledged">
                <p className="setup-note">
                  Clarification acknowledged. Both sources will be included and the disputed
                  fact will not be claimed as documented experience.
                </p>
                <button
                  type="button"
                  className="secondary-button"
                  onClick={() => {
                    setDraft(conflict.clarificationDraft);
                    setComposerError(null);
                    window.setTimeout(() => composerRef.current?.focus(), 0);
                  }}
                >
                  Insert clarification draft
                </button>
              </div>
            ) : null}
            <div className="conflict-actions">
              <button
                type="button"
                className="secondary-button"
                onClick={() => {
                  setConflictProjectPickerOpen((value) => !value);
                  setConflictCorrectionOpen(false);
                }}
              >
                Different project
              </button>
              <button
                type="button"
                className="secondary-button"
                onClick={() => {
                  setConflictCorrectionOpen((value) => !value);
                  setConflictProjectPickerOpen(false);
                }}
              >
                Correct project fact
              </button>
              {!conflictAcknowledged ? (
                <button
                  type="button"
                  className="secondary-button"
                  onClick={() => {
                    void handleAcknowledgeConflict(conflict.fingerprint);
                  }}
                >
                  Help me clarify
                </button>
              ) : null}
            </div>
            {conflictProjectPickerOpen ? (
              <div className="session-inline-form">
                <select
                  className="text-input select-input"
                  aria-label="Choose a different project"
                  defaultValue=""
                  onChange={(event) => {
                    const value = event.currentTarget.value;
                    if (value.length > 0) {
                      void handleProjectChange(value);
                    }
                  }}
                >
                  <option value="" disabled>
                    Choose a project…
                  </option>
                  {snapshot.projects.map((project) => (
                    <option key={project.id} value={project.id}>
                      {project.name}
                      {project.technologies.length > 0
                        ? ` · ${project.technologies.join(", ")}`
                        : ""}
                    </option>
                  ))}
                </select>
              </div>
            ) : null}
            {conflictCorrectionOpen ? (
              <form
                className="session-inline-form"
                data-escape-owner
                onSubmit={(event) => {
                  event.preventDefault();
                  void handleAddCorrection(
                    conflict.projectId,
                    conflictCorrectionText,
                    undefined,
                    (message) => setConflictActionError(message),
                  );
                }}
              >
                <input
                  className="text-input"
                  type="text"
                  value={conflictCorrectionText}
                  onChange={(event) => {
                    setConflictCorrectionText(event.currentTarget.value);
                    setConflictActionError(null);
                  }}
                  placeholder={`Corrected fact for ${conflict.projectName}`}
                  aria-label="Corrected project fact"
                  onKeyDown={(event) => {
                    if (event.key === "Escape") {
                      event.preventDefault();
                      event.stopPropagation();
                      setConflictCorrectionOpen(false);
                    }
                  }}
                />
                <button
                  type="submit"
                  className="secondary-button"
                  disabled={conflictCorrectionText.trim().length === 0}
                >
                  Save correction
                </button>
              </form>
            ) : null}
            {conflictActionError ? (
              <p className="form-error" role="alert">
                {conflictActionError}
              </p>
            ) : null}
          </div>
        ) : null}

        {nonConflictPrompt ? (
          <div className="grounding-panel" role="status">
            <p className="grounding-title">
              <strong>
                {nonConflictPrompt.kind === "scope_choice"
                  ? "Context scope check"
                  : nonConflictPrompt.kind === "ask_database"
                    ? "Clarify reported experience"
                    : nonConflictPrompt.kind === "technology_choice"
                      ? "Choose a technology"
                      : nonConflictPrompt.kind === "project_choice"
                        ? "Choose a project"
                        : "Choose Reply to"}
              </strong>
            </p>
            <p className="setup-note">{nonConflictPrompt.message}</p>
            {nonConflictPrompt.kind === "reply_to" ? (
              <div className="conflict-actions">
                <button
                  type="button"
                  className="secondary-button"
                  onClick={() => replySelectRef.current?.focus()}
                >
                  Choose in Reply to
                </button>
                <button
                  type="button"
                  className="text-button"
                  onClick={() => setActivePrompt(null)}
                >
                  Dismiss
                </button>
              </div>
            ) : null}
            {nonConflictPrompt.kind === "project_choice" ? (
              <div className="choice-list">
                {nonConflictPrompt.projectChoices.map((project) => (
                  <button
                    key={project.id}
                    type="button"
                    className="secondary-button"
                    onClick={() => {
                      void handleProjectChange(project.id);
                    }}
                  >
                    {project.name}
                    {project.dates ? ` · ${project.dates}` : ""}
                  </button>
                ))}
                <button
                  type="button"
                  className="text-button"
                  onClick={() => setActivePrompt(null)}
                >
                  Cancel
                </button>
              </div>
            ) : null}
            {nonConflictPrompt.kind === "technology_choice" &&
            nonConflictPrompt.projectId ? (
              <div className="choice-list">
                {nonConflictPrompt.technologyChoices.map((technology) => (
                  <button
                    key={technology}
                    type="button"
                    className="secondary-button"
                    onClick={() => {
                      void handleTechnologyChoice(nonConflictPrompt.projectId ?? "", technology);
                    }}
                  >
                    {technology}
                  </button>
                ))}
                <button
                  type="button"
                  className="text-button"
                  onClick={() => setActivePrompt(null)}
                >
                  Cancel
                </button>
              </div>
            ) : null}
            {nonConflictPrompt.kind === "ask_database" ? (
              promptNoteQuestionId ? (
                <form
                  className="session-inline-form"
                  data-escape-owner
                  onSubmit={(event) => {
                    event.preventDefault();
                    if (promptNoteQuestionId !== null) {
                      void handleSavePromptNote(promptNoteQuestionId);
                    }
                  }}
                >
                  <input
                    className="text-input"
                    type="text"
                    value={promptNoteDraft}
                    onChange={(event) => setPromptNoteDraft(event.currentTarget.value)}
                    placeholder={`I said… note for ${promptNoteQuestionId}`}
                    aria-label="Database you used"
                    disabled={promptNoteSaving}
                    maxLength={1000}
                    onKeyDown={(event) => {
                      if (event.nativeEvent.isComposing || event.keyCode === 229) {
                        if (event.key === "Enter") {
                          event.preventDefault();
                        }
                        return;
                      }
                      if (event.key === "Escape") {
                        event.preventDefault();
                        event.stopPropagation();
                        setActivePrompt(null);
                      }
                    }}
                  />
                  <button
                    type="submit"
                    className="secondary-button"
                    disabled={promptNoteSaving || promptNoteDraft.trim().length === 0}
                  >
                    {promptNoteSaving ? "Saving..." : "Save note"}
                  </button>
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => setActivePrompt(null)}
                  >
                    Cancel
                  </button>
                </form>
              ) : (
                <div className="conflict-actions">
                  <button
                    type="button"
                    className="secondary-button"
                    onClick={() => {
                      setActivePrompt(null);
                      window.setTimeout(() => composerRef.current?.focus(), 0);
                    }}
                  >
                    Edit message
                  </button>
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => setActivePrompt(null)}
                  >
                    Dismiss
                  </button>
                </div>
              )
            ) : null}
            {nonConflictPrompt.kind === "scope_choice" ? (
              <div className="conflict-actions">
                <button
                  type="button"
                  className="secondary-button"
                  onClick={() => {
                    void handleStartScopeWidening();
                  }}
                >
                  Switch to Interview context…
                </button>
                <button
                  type="button"
                  className="secondary-button"
                  onClick={() => {
                    setActivePrompt(null);
                    const pendingDraft = pendingSpeechDraftRef.current;
                    if (pendingDraft) {
                      void submitQuestion(pendingDraft.text, true, pendingDraft.id);
                    } else {
                      void submitQuestion(draft.trim(), true);
                    }
                  }}
                >
                  Stay in Problem only
                </button>
                <button
                  type="button"
                  className="text-button"
                  onClick={() => setActivePrompt(null)}
                >
                  Cancel
                </button>
              </div>
            ) : null}
          </div>
        ) : null}

        {codingType ? (
          <div className="composer-toolbar">
            {snapshot.topics.length > 0 ? (
              <label className="composer-select-label">
                Reply to
                <select
                  ref={replySelectRef}
                  className="text-input select-input composer-select"
                  value={replyTarget}
                  onChange={(event) => {
                    setReplyTarget(event.currentTarget.value);
                    setActivePrompt(null);
                    setComposerError(null);
                  }}
                >
                  <option value="auto">
                    Auto ({snapshot.activeTopicId ?? "active problem"})
                  </option>
                  <option value="new">New problem</option>
                  {snapshot.topics.map((topic) => (
                    <option key={topic.id} value={topic.id}>
                      {topic.id}: {topic.preview}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}
            <label className="composer-select-label">
              Language
              <select
                className="text-input select-input composer-select"
                value={selectedLanguageValue}
                onChange={(event) => {
                  void handleLanguageSelect(event.currentTarget.value);
                }}
              >
                <option value="auto">Auto</option>
                {STANDARD_LANGUAGES.map((language) => (
                  <option key={language} value={language}>
                    {language}
                  </option>
                ))}
                <option value="custom">Custom…</option>
              </select>
            </label>
            <label className="composer-select-label">
              Response
              <select
                className="text-input select-input composer-select"
                value={snapshot.responseOverride}
                onChange={(event) => {
                  void handleResponseModeChange(event.currentTarget.value as ResponseMode);
                }}
              >
                {RESPONSE_MODE_OPTIONS.map((mode) => (
                  <option key={mode} value={mode}>
                    {RESPONSE_MODE_LABELS[mode]}
                  </option>
                ))}
              </select>
            </label>
            {showCustomLanguage ? (
              <div className="composer-custom-language" data-escape-owner>
                <input
                  ref={customLanguageInputRef}
                  className="text-input composer-custom-input"
                  type="text"
                  value={customLanguageDraft}
                  onChange={(event) => setCustomLanguageDraft(event.currentTarget.value)}
                  placeholder="Type a language"
                  aria-label="Custom language"
                  maxLength={40}
                  onKeyDown={(event) => {
                    if (event.nativeEvent.isComposing || event.keyCode === 229) {
                      if (event.key === "Enter") {
                        event.preventDefault();
                      }
                      return;
                    }
                    if (event.key === "Escape") {
                      event.preventDefault();
                      event.stopPropagation();
                      setCustomLanguageMode(false);
                      setCustomLanguageDraft(snapshotRef.current.codeLanguagePreference ?? "");
                      composerRef.current?.focus();
                    } else if (event.key === "Enter") {
                      event.preventDefault();
                      void handleSaveCustomLanguage();
                    }
                  }}
                />
                <button
                  type="button"
                  className="text-button"
                  onClick={() => {
                    void handleSaveCustomLanguage();
                  }}
                >
                  Set
                </button>
              </div>
            ) : null}
          </div>
        ) : null}

        {snapshot.responseOverride !== "auto" || linkedCode ? (
          <div className="draft-chips">
            {snapshot.responseOverride !== "auto" ? (
              <span className="draft-chip">
                Format override: {RESPONSE_MODE_LABELS[snapshot.responseOverride]} · this
                submission only
              </span>
            ) : null}
            {linkedCode ? (
              <span className="draft-chip">
                Using code from {linkedCode.attemptId} block {linkedCode.blockIndex + 1}
                {linkedCode.language ? ` (${linkedCode.language})` : ""}
                <button
                  type="button"
                  className="chip-remove"
                  aria-label="Remove linked code"
                  onClick={() => setLinkedCode(null)}
                >
                  ×
                </button>
              </span>
            ) : null}
          </div>
        ) : null}

        <textarea
          ref={composerRef}
          className="text-input composer-input"
          value={draft}
          rows={2}
          placeholder="Type a question…"
          aria-label="Question"
          autoComplete="off"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          onChange={(event) => setDraft(event.currentTarget.value)}
          onPaste={(event) => {
            event.preventDefault();
            const text = event.clipboardData.getData("text/plain");
            if (!text) {
              return;
            }
            const target = event.currentTarget;
            const start = target.selectionStart;
            const end = target.selectionEnd;
            const next = draft.slice(0, start) + text + draft.slice(end);
            setDraft(next);
            const nextCursor = start + text.length;
            window.requestAnimationFrame(() => {
              target.selectionStart = nextCursor;
              target.selectionEnd = nextCursor;
            });
          }}
          onDragOver={(event) => event.preventDefault()}
          onDrop={(event) => event.preventDefault()}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || event.keyCode === 229) {
              return;
            }
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              if (snapshotRef.current.activeAttemptId) {
                setComposerError(
                  "Abort the current answer before sending another question.",
                );
                return;
              }
              void submitQuestion();
            }
          }}
        />
        <div className="composer-footer">
          <span className="composer-hint">
            Enter sends · Shift+Enter newline · Esc abort when no editor or dialog owns Esc
          </span>
          <div className="composer-actions">
            {snapshot.activeAttemptId ? (
              <>
                <button
                  type="button"
                  className="secondary-button"
                  disabled={aborting || sending || draft.trim().length === 0}
                  title="Retire the current stream, keep its partial text outside context, and send the typed draft now."
                  onClick={() => {
                    void submitQuestion(undefined, false, null, { replaceCurrent: true });
                  }}
                >
                  Abort and send
                </button>
                <button
                  type="button"
                  className="secondary-button"
                  disabled={aborting}
                  onClick={handleAbort}
                >
                  {aborting ? "Stopping…" : "Abort"}
                </button>
              </>
            ) : (
              <button
                type="button"
                className="primary-button"
                disabled={sending || draft.trim().length === 0}
                onClick={() => {
                  void submitQuestion();
                }}
              >
                {sending ? "Sending..." : "Send"}
              </button>
            )}
          </div>
        </div>
      </div>

      {modelDialogOpen ? (
        <SessionModelDialog
          sessionId={snapshot.sessionId}
          provider={snapshot.provider}
          setupGeneration={snapshot.setupGeneration}
          credentialRevision={snapshot.credentialRevision}
          currentModelId={snapshot.model.id}
          baseRevision={snapshot.revision}
          onClose={() => setModelDialogOpen(false)}
          onSelected={(next) => {
            applySnapshot(next);
            setModelDialogOpen(false);
            setComposerError(null);
            setComposerNotice(`Future answer requests use ${next.model.name}.`);
          }}
        />
      ) : null}

      {paused ? (
        <div
          className="session-paused-overlay"
          role="dialog"
          aria-modal="true"
          aria-labelledby="session-paused-title"
        >
          <div className="session-paused-card">
            <h2 id="session-paused-title">Session paused</h2>
            <p className="setup-note">
              The window was hidden or the computer was locked or asleep. Listening was stopped,
              active answers were canceled, and captions or audio are not replayed; text, speech
              drafts and interrupted answers stay only in RAM. Resume explicitly to continue.
              No missed speech is replayed, no answer restarts automatically, and listening stays
              off until you start it again.
            </p>
            <button
              type="button"
              className="primary-button"
              onClick={() => {
                pausedRef.current = false;
                setPaused(false);
                window.setTimeout(() => composerRef.current?.focus(), 0);
              }}
            >
              Resume session
            </button>
          </div>
        </div>
      ) : null}

      {reviewDialogOpen && reviewDocs ? (
        <div
          className="modal-backdrop"
          role="presentation"
          onMouseDown={(event) => {
            if (event.target === event.currentTarget && !reviewBusy) {
              setReviewDialogOpen(false);
            }
          }}
        >
          <div
            className="session-dialog review-dialog"
            role="dialog"
            aria-modal="true"
            aria-labelledby="scope-review-title"
            data-escape-owner
          >
            <div className="session-dialog-header">
              <div>
                <h2 id="scope-review-title">Review before widening disclosure</h2>
                <p className="setup-note">
                  Switching to Interview context widens disclosure: future answer requests
                  include both reviewed texts below. Data already received by a provider is
                  not retracted. Review both texts before continuing.
                </p>
              </div>
              <button
                type="button"
                className="text-button"
                disabled={reviewBusy}
                onClick={() => setReviewDialogOpen(false)}
              >
                Cancel
              </button>
            </div>
            <div className="review-doc">
              <label className="review-check">
                <input
                  type="checkbox"
                  checked={reviewResumeChecked}
                  onChange={(event) => setReviewResumeChecked(event.currentTarget.checked)}
                />
                I reviewed the résumé text again
              </label>
              <pre className="review-doc-text">{reviewDocs.resumeText}</pre>
            </div>
            <div className="review-doc">
              <label className="review-check">
                <input
                  type="checkbox"
                  checked={reviewJdChecked}
                  onChange={(event) => setReviewJdChecked(event.currentTarget.checked)}
                />
                I reviewed the job description text again
              </label>
              <pre className="review-doc-text">{reviewDocs.jobDescriptionText}</pre>
            </div>
            {reviewError ? (
              <p className="form-error" role="alert">
                {reviewError}
              </p>
            ) : null}
            <div className="step-actions">
              <button
                type="button"
                className="secondary-button"
                disabled={reviewBusy}
                onClick={() => setReviewDialogOpen(false)}
              >
                Back
              </button>
              <button
                type="button"
                className="primary-button"
                disabled={reviewBusy || !reviewResumeChecked || !reviewJdChecked}
                onClick={() => {
                  void handleWidenScope();
                }}
              >
                {reviewBusy ? "Saving..." : "Switch scope"}
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
