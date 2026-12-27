import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { AnswerMarkdown } from "./AnswerMarkdown";
import type {
  AnswerChannelEvent,
  AttemptTiming,
  CatalogResponse,
  ModelInfo,
  ListeningChangedPayload,
  ListeningSnapshot,
  SendQuestionOutcome,
  SessionSnapshot,
  ScreenshotBeginResponse,
  ScreenshotCaptureResponse,
  SpeechDraft,
} from "../types";

const DEFAULT_SCREENSHOT_PROMPT =
  "Explain or solve the question visible in this screenshot.";

interface SessionWorkspaceProps {
  initialSnapshot: SessionSnapshot;
  shortcutsPanelOpen: boolean;
  screenshotShortcut?: string;
  focusSignal: number;
  onSessionEnded: () => void;
  onListeningActivityChange?: (sessionId: number, active: boolean) => void;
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

function listeningActive(listening: ListeningSnapshot): boolean {
  return (
    listening.desired ||
    listening.state === "starting" ||
    listening.state === "listening" ||
    listening.state === "reconnecting" ||
    listening.state === "stopping"
  );
}

function responseTiming(timing: AttemptTiming) {
  const first = timing.firstVisibleTextMs;
  if (first == null) return null;
  const received = timing.firstVisibleReceivedAtSessionMs;
  const end = timing.estimatedLastWordEndSessionMs;
  const seconds = (ms: number) => (ms / 1000).toFixed(2) + " s";
  return (
    <span className="response-timing">
      First text {seconds(first)}
      {received != null && end != null && received >= end
        ? " · ~" + seconds(received - end) + " after speech" : ""}
    </span>
  );
}

function activeAttemptId(snapshot: SessionSnapshot): string | null {
  return snapshot.activeAttemptId;
}

function canRetryQuestion(
  active: boolean,
  question: SessionSnapshot["questions"][number],
): boolean {
  if (active || question.screenshot) {
    return false;
  }
  const attempt = question.attempts[question.attempts.length - 1];
  if (!attempt || attempt.origin === "local_notice") {
    return false;
  }
  return (
    attempt.status === "failed" ||
    attempt.status === "incomplete" ||
    attempt.status === "stopped" ||
    (attempt.status === "completed" && attempt.contextChanged)
  );
}

// Stream deltas only replace the active question. Keep older Markdown
// and code blocks mounted without rendering every turn on every token.
const ChatTurn = memo(function ChatTurn({
  question, active, sending, handleRetry,
}: {
  question: SessionSnapshot["questions"][number];
  active: boolean;
  sending: boolean;
  handleRetry: (questionId: string) => Promise<void>;
}) {
  const latestAttempt = question.attempts[question.attempts.length - 1];
  const retryable = canRetryQuestion(active, question);
  const status = latestAttempt?.status;
  return (
    <div className="simple-turn">
      <div className="simple-user-message">
        <div className="simple-user-text">{question.text}</div>
        {question.screenshot ? (
          <span className="simple-screenshot-note">
            Screenshot no longer available
          </span>
        ) : null}
      </div>
      <div className="simple-assistant-message">
        {!latestAttempt ? null : latestAttempt.origin === "local_notice" ? (
          <div className="simple-assistant-text">{latestAttempt.text}</div>
        ) : (
          <>
            {latestAttempt.text.length > 0 ? (
              <AnswerMarkdown
                text={latestAttempt.text}
                completed={latestAttempt.status === "completed"}
                questionId={question.id}
                attemptId={latestAttempt.id}
              />
            ) : status === "starting" || status === "streaming" ? (
              <p className="simple-thinking">Thinking…</p>
            ) : null}
            {status !== "completed" &&
            status !== "starting" &&
            status !== "streaming" ? (
              <p
                className={`simple-attempt-status${
                  status === "failed" ? " is-error" : ""
                }`}
                role={status === "failed" ? "alert" : "status"}
              >
                {status === "stopped"
                  ? "Stopped."
                  : latestAttempt.message ??
                    (status === "incomplete"
                      ? "Incomplete response."
                      : latestAttempt.text.length > 0
                        ? "Incomplete response."
                        : "Could not get an answer.")}
              </p>
            ) : null}
            {status === "completed" && responseTiming(latestAttempt.timing)}
            {retryable ? (
              <button
                type="button"
                className="text-button simple-retry-button"
                disabled={sending}
                onClick={() => {
                  void handleRetry(question.id);
                }}
              >
                Retry
              </button>
            ) : null}
          </>
        )}
      </div>
    </div>
  );
});

export function SessionWorkspace({
  initialSnapshot,
  shortcutsPanelOpen,
  screenshotShortcut,
  focusSignal,
  onSessionEnded,
  onListeningActivityChange,
}: SessionWorkspaceProps) {
  const [snapshot, setSnapshot] = useState<SessionSnapshot>(initialSnapshot);
  const snapshotRef = useRef<SessionSnapshot>(initialSnapshot);
  const [draft, setDraft] = useState("");
  const draftRef = useRef("");
  const [error, setError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const sendingRef = useRef(false);
  const [aborting, setAborting] = useState(false);
  const [listeningBusy, setListeningBusy] = useState(false);
  const listeningBusyRef = useRef(false);
  const [ending, setEnding] = useState(false);
  const [paused, setPaused] = useState(false);
  const pausedRef = useRef(false);
  const [sourceBusy, setSourceBusy] = useState(false);
  const sourceBusyRef = useRef(false);
  const [screenshotBusy, setScreenshotBusy] = useState(false);
  const screenshotBusyRef = useRef(false);
  const [screenshotPreviewUrl, setScreenshotPreviewUrl] = useState<string | null>(null);
  const screenshotSeqRef = useRef(0);
  const screenshotAutofillRef = useRef<number | null>(null);
  const submissionCounterRef = useRef(0);
  const scrollRef = useRef<HTMLDivElement>(null);
  const nearBottomRef = useRef(true);
  const composerRef = useRef<HTMLTextAreaElement>(null);

  const updateDraft = useCallback((value: string) => {
    draftRef.current = value;
    setDraft(value);
  }, []);

  const [models, setModels] = useState<ModelInfo[]>([initialSnapshot.model]);
  const [changingModel, setChangingModel] = useState(false);
  const modelOptions = useMemo(() => {
    const names = new Set<string>();
    const duplicates = new Set<string>();
    for (const model of models) {
      if (names.has(model.name)) duplicates.add(model.name);
      names.add(model.name);
    }
    return models.map(model => (
      <option key={model.id} value={model.id} title={model.id}>
        {duplicates.has(model.name) ? model.id : model.name || model.id}
      </option>
    ));
  }, [models]);

  useEffect(() => {
    let disposed = false;
    const { provider, setupGeneration, credentialRevision } = initialSnapshot;
    void invoke<CatalogResponse>("discover_models", {
      provider, refresh: false, operationId: Date.now(),
    }).then(result => {
      if (disposed || result.stale || result.provider !== provider ||
          result.setupGeneration !== setupGeneration ||
          result.credentialRevision !== credentialRevision) return;
      if (result.error) {
        setError(result.error.message);
      } else if (result.models.length) {
        setModels(result.models);
      }
    }).catch(() => {
      if (!disposed) setError("Could not load the model list. The current model is still selected.");
    });
    return () => { disposed = true; };
  }, [initialSnapshot]);

  useLayoutEffect(() => {
    const input = composerRef.current;
    if (!input) return;
    input.style.height = "auto";
    input.style.height = Math.min(input.scrollHeight, 112) + "px";
  }, [draft]);

  const fullRevision = useRef(snapshot.revision);
  const applySnapshot = useCallback((next: SessionSnapshot) => {
    const current = snapshotRef.current;
    if (next.sessionId !== current.sessionId || next.revision < fullRevision.current) {
      return;
    }
    fullRevision.current = next.revision;
    if (next.listening.sequence < current.listening.sequence) {
      next = { ...next, listening: current.listening, revision: Math.max(next.revision, current.revision) };
    }
    snapshotRef.current = next;
    setSnapshot(next);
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

  const applyDelta = useCallback(
    (
      sessionId: number,
      questionId: string,
      attemptId: string,
      seq: number,
      delta: string,
    ) => {
      const current = snapshotRef.current;
      if (current.sessionId !== sessionId || current.activeAttemptId !== attemptId) {
        return;
      }
      let found = false;
      const questions = current.questions.map((question) => {
        if (question.id !== questionId) {
          return question;
        }
        let changed = false;
        const attempts = question.attempts.map((attempt) => {
          if (attempt.id !== attemptId || seq <= attempt.deltaSeq) {
            return attempt;
          }
          found = true;
          changed = true;
          return {
            ...attempt,
            status: attempt.status === "starting" ? ("streaming" as const) : attempt.status,
            text: attempt.text + delta,
            deltaSeq: seq,
          };
        });
        return changed ? { ...question, attempts } : question;
      });
      if (!found) {
        return;
      }
      const next: SessionSnapshot = { ...current, questions };
      snapshotRef.current = next;
      setSnapshot(next);
    },
    [],
  );

  const handleChannelEvent = useCallback(
    (event: AnswerChannelEvent) => {
      if (event.type === "accepted") {
        setAborting(false);
        applySnapshot(event.snapshot);
        if (event.snapshot.screenshot === null) {
          screenshotSeqRef.current += 1;
          screenshotAutofillRef.current = null;
          screenshotBusyRef.current = false;
          setScreenshotPreviewUrl(null);
          setScreenshotBusy(false);
        }
        return;
      }
      if (event.type === "done") {
        setAborting(false);
        if (event.sessionId === snapshotRef.current.sessionId) {
          applySnapshot(event.snapshot);
        }
        return;
      }
      if (event.sessionId !== snapshotRef.current.sessionId) {
        return;
      }
      applyDelta(event.sessionId, event.questionId, event.attemptId, event.seq, event.delta);
    },
    [applyDelta, applySnapshot],
  );

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen<AnswerChannelEvent>("answer-channel", (event) => {
      if (!disposed) {
        handleChannelEvent(event.payload);
      }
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

  const listeningIsActive = listeningActive(snapshot.listening);
  useEffect(() => {
    onListeningActivityChange?.(snapshot.sessionId, listeningIsActive);
  }, [listeningIsActive, onListeningActivityChange, snapshot.sessionId]);

  useEffect(() => {
    const timer = window.setTimeout(() => document.hasFocus() && composerRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, [focusSignal]);

  useEffect(() => {
    if (nearBottomRef.current && scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [snapshot]);

  const startScreenshot = useCallback(async () => {
    if (screenshotBusyRef.current || pausedRef.current) {
      return;
    }
    screenshotBusyRef.current = true;
    setScreenshotBusy(true);
    setError(null);
    const seq = screenshotSeqRef.current + 1;
    screenshotSeqRef.current = seq;
    screenshotAutofillRef.current = null;
    setScreenshotPreviewUrl(null);
    let begunRevision: number | null = null;
    const sessionId = snapshotRef.current.sessionId;
    try {
      const current = snapshotRef.current;
      const begun = await invoke<ScreenshotBeginResponse>("begin_screenshot", {
        sessionId,
        baseRevision: current.revision,
      });
      begunRevision = begun.revision;
      if (seq !== screenshotSeqRef.current) {
        void invoke("cancel_screenshot", { sessionId, revision: begun.revision }).catch(() => {});
        return;
      }
      applySnapshot(begun.snapshot);
      const result = await invoke<ScreenshotCaptureResponse>("capture_top_screenshot", {
        sessionId,
        revision: begun.revision,
      });
      if (seq !== screenshotSeqRef.current) {
        return;
      }
      applySnapshot(result.snapshot);
      setScreenshotPreviewUrl(result.previewDataUrl);
      if (draftRef.current.trim().length === 0) {
        screenshotAutofillRef.current = result.revision;
        updateDraft(DEFAULT_SCREENSHOT_PROMPT);
      }
    } catch (caught: unknown) {
      if (seq !== screenshotSeqRef.current) {
        return;
      }
      setScreenshotPreviewUrl(null);
      setError(errorText(caught, "The screenshot could not be captured."));
      if (begunRevision !== null) {
        try {
          const snapped = await invoke<SessionSnapshot>("cancel_screenshot", {
            sessionId,
            revision: begunRevision,
          });
          applySnapshot(snapped);
        } catch {
          // Nothing remains to cancel.
        }
      }
    } finally {
      if (seq === screenshotSeqRef.current) {
        screenshotBusyRef.current = false;
        setScreenshotBusy(false);
      }
    }
  }, [applySnapshot, updateDraft]);

  const removeScreenshot = async () => {
    if (screenshotBusyRef.current) {
      return;
    }
    screenshotSeqRef.current += 1;
    const current = snapshotRef.current;
    setError(null);
    try {
      const next = await invoke<SessionSnapshot>("remove_screenshot", {
        sessionId: current.sessionId,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      setScreenshotPreviewUrl(null);
      if (
        screenshotAutofillRef.current !== null &&
        draftRef.current.trim() === DEFAULT_SCREENSHOT_PROMPT
      ) {
        screenshotAutofillRef.current = null;
        updateDraft("");
      }
    } catch (caught: unknown) {
      setError(errorText(caught, "The screenshot could not be removed."));
    }
  };

  const handleAbort = useCallback(() => {
    const current = snapshotRef.current;
    const attemptId = activeAttemptId(current);
    if (!attemptId) {
      return;
    }
    setAborting(true);
    setError(null);
    void invoke<void>("abort_answer", {
      sessionId: current.sessionId,
      attemptId,
    }).catch((caught: unknown) => {
      setAborting(false);
      setError(errorText(caught, "The answer could not be stopped."));
    });
  }, []);

  const submitQuestion = async () => {
    if (changingModel) return;
    const current = snapshotRef.current;
    if (sendingRef.current) {
      return;
    }
    const trimmed = draftRef.current.trim();
    if (trimmed.length === 0) {
      setError(
        current.screenshot
          ? "Type a message for this screenshot."
          : "Type a message first.",
      );
      return;
    }
    const pending = current.screenshot;
    if (pending && !pending.compatible) {
      setError(
        pending.compatibilityMessage ??
          "The selected model does not support screenshots.",
      );
      return;
    }
    sendingRef.current = true;
    setSending(true);
    setError(null);
    nearBottomRef.current = true;
    submissionCounterRef.current += 1;
    const channel = new Channel<AnswerChannelEvent>();
    channel.onmessage = handleChannelEvent;
    try {
      const outcome = await invoke<SendQuestionOutcome>("send_question", {
        sessionId: current.sessionId,
        text: trimmed,
        replyTarget: null,
        linkedCode: null,
        baseRevision: current.revision,
        allowPersonalInProblemOnly: false,
        speechDraftId: null,
        screenshotRevision: pending ? pending.revision : null,
        submissionId: `${Date.now()}-${submissionCounterRef.current}`,
        replyToQuestionIds: null,
        replaceCurrent: true,
        channel,
      });
      if (outcome.status === "accepted") {
        updateDraft(draftRef.current.trim() === trimmed ? "" : draftRef.current);
        if (pending) {
          screenshotAutofillRef.current = null;
          setScreenshotPreviewUrl(null);
        }
      } else {
        setError(outcome.message ?? "Message was not sent.");
      }
    } catch (caught: unknown) {
      setError(errorText(caught, "Message failed to send."));
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  };

  const handleRetry = useCallback(async (questionId: string) => {
    if (sendingRef.current || snapshotRef.current.activeAttemptId) {
      return;
    }
    sendingRef.current = true;
    setSending(true);
    setError(null);
    const channel = new Channel<AnswerChannelEvent>();
    channel.onmessage = handleChannelEvent;
    try {
      await invoke<void>("retry_answer", {
        sessionId: snapshotRef.current.sessionId,
        questionId,
        baseRevision: snapshotRef.current.revision,
        channel,
      });
    } catch (caught: unknown) {
      setError(errorText(caught, "The answer could not be retried."));
    } finally {
      sendingRef.current = false;
      setSending(false);
    }
  }, [handleChannelEvent]);

  const changeModel = async (modelId: string) => {
    const current = snapshotRef.current;
    if (changingModel || current.model.id === modelId) return;
    setChangingModel(true);
    setError(null);
    try {
      const next = await invoke<SessionSnapshot>("set_session_model", {
        sessionId: current.sessionId, modelId, baseRevision: current.revision,
      });
      applySnapshot(next);
    } catch (caught: unknown) {
      setError(errorText(caught, "Could not switch models. Please try again."));
    } finally {
      setChangingModel(false);
    }
  };

  const handleSelectSource = async (sourceId: string) => {
    if (sourceBusyRef.current || listeningActive(snapshotRef.current.listening)) {
      return;
    }
    sourceBusyRef.current = true;
    setSourceBusy(true);
    setError(null);
    const current = snapshotRef.current;
    try {
      const next = await invoke<SessionSnapshot>("select_listening_source", {
        sessionId: current.sessionId,
        sourceId,
        baseRevision: current.revision,
      });
      applySnapshot(next);
    } catch (caught: unknown) {
      setError(errorText(caught, "The audio source could not be selected."));
    } finally {
      sourceBusyRef.current = false;
      setSourceBusy(false);
    }
  };

  const handleToggleListening = async () => {
    if (listeningBusyRef.current) {
      return;
    }
    listeningBusyRef.current = true;
    setListeningBusy(true);
    setError(null);
    const current = snapshotRef.current;
    const wasActive = listeningActive(current.listening);
    try {
      if (wasActive) {
        const next = await invoke<ListeningSnapshot | null>("stop_listening", {
          sessionId: current.sessionId,
        });
        if (next) {
          applyListeningUpdate(next);
        }
        try {
          const fresh = await invoke<SessionSnapshot | null>("get_session_snapshot");
          if (fresh) {
            applySnapshot(fresh);
          }
        } catch {
          // The listening event keeps the view current.
        }
        return;
      }
      if (current.listening.manualMode) {
        throw new Error("Listening is unavailable in manual chat.");
      }
      if (!current.listening.deepgramConfigured) {
        throw new Error("Save a Deepgram key in setup to use listening.");
      }
      if (current.listening.selectedSourceId !== "microphone" && current.listening.selectedSourceId !== "speaker") {
        const selected = await invoke<SessionSnapshot>("select_listening_source", {
          sessionId: current.sessionId,
          sourceId: "speaker",
          baseRevision: current.revision,
        });
        applySnapshot(selected);
      }
      const started = await invoke<ListeningSnapshot>("start_listening", {
        sessionId: current.sessionId,
      });
      applyListeningUpdate(started);
    } catch (caught: unknown) {
      if (!wasActive) {
        try {
          await invoke("stop_listening", { sessionId: current.sessionId });
        } catch {
          // Nothing was started.
        }
        try {
          const fresh = await invoke<SessionSnapshot | null>("get_session_snapshot");
          if (fresh) {
            applySnapshot(fresh);
          }
        } catch {
          // Ignore refresh failure.
        }
      }
      setError(errorText(caught, "Listening could not be changed."));
    } finally {
      listeningBusyRef.current = false;
      setListeningBusy(false);
    }
  };

  const useSpeechDraft = async (speechDraft: SpeechDraft) => {
    const current = snapshotRef.current;
    setError(null);
    try {
      const next = await invoke<SessionSnapshot>("clear_speech_draft", {
        sessionId: current.sessionId,
        draftId: speechDraft.id,
        baseRevision: current.revision,
      });
      applySnapshot(next);
      const combined =
        draftRef.current.trim().length > 0
          ? `${speechDraft.text}\n${draftRef.current}`
          : speechDraft.text;
      updateDraft(combined);
      window.setTimeout(() => document.hasFocus() && composerRef.current?.focus(), 0);
    } catch (caught: unknown) {
      setError(errorText(caught, "The speech draft could not be moved."));
    }
  };

  const updateSpeechDraft = async (draftId: string, prioritize = false) => {
    const current = snapshotRef.current;
    setError(null);
    try {
      const next = await invoke<SessionSnapshot>(prioritize ? "prioritize_transcript" : "clear_speech_draft", {
        sessionId: current.sessionId,
        draftId,
        baseRevision: current.revision,
      });
      applySnapshot(next);
    } catch (caught: unknown) {
      setError(errorText(caught, "The transcript changed. Please try again."));
    }
  };

  const handleEndSession = async () => {
    if (ending) {
      return;
    }
    setEnding(true);
    setError(null);
    try {
      await invoke<void>("end_session", {
        sessionId: snapshotRef.current.sessionId,
      });
      onSessionEnded();
    } catch (caught: unknown) {
      setEnding(false);
      setError(errorText(caught, "The session could not be ended."));
    }
  };

  useEffect(() => {
    const handleVisibilityChange = () => {
      if (document.visibilityState !== "hidden") {
        return;
      }
      pausedRef.current = true;
      setPaused(true);
      screenshotSeqRef.current += 1;
      screenshotBusyRef.current = false;
      screenshotAutofillRef.current = null;
      setScreenshotPreviewUrl(null);
      setScreenshotBusy(false);
      const current = snapshotRef.current;
      void invoke<SessionSnapshot>("set_session_paused", {
        paused: true,
        sessionId: current.sessionId,
      })
        .then((next) => {
          if (next) {
            applySnapshot(next);
          }
        })
        .catch(() => {});
      if (listeningActive(current.listening)) {
        void invoke<ListeningSnapshot | null>("stop_listening", {
          sessionId: current.sessionId,
        }).catch(() => {});
      }
    };
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => document.removeEventListener("visibilitychange", handleVisibilityChange);
  }, [applySnapshot]);

  useEffect(() => {
    const capture = () => {
      if (!shortcutsPanelOpen && !ending && !sending) void startScreenshot();
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (shortcutsPanelOpen) {
        return;
      }
      if (
        event.key === "Escape" &&
        !event.repeat &&
        !event.defaultPrevented &&
        snapshotRef.current.activeAttemptId
      ) {
        event.preventDefault();
        handleAbort();
      }
    };
    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("screenshot-shortcut", capture);
    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("screenshot-shortcut", capture);
    };
  }, [ending, sending, handleAbort, shortcutsPanelOpen, startScreenshot]);

  const listening = snapshot.listening;
  const isListeningActive = listeningIsActive;
  const listenLabel = listeningBusy ? "Please wait" : isListeningActive ? "Stop listening" : "Start listening";
  const canListen = listening.deepgramConfigured && !listening.manualMode;
  const active = activeAttemptId(snapshot) !== null;
  const pendingScreenshot = snapshot.screenshot;
  const screenshotBlocksSend =
    pendingScreenshot !== null &&
    (!pendingScreenshot.compatible || screenshotPreviewUrl === null);
  const latestDrafts = listening.drafts;
  const queued = latestDrafts.filter((item) => !item.held && item.detectedRoute === "final_transcript");
  const liveTranscript = listening.liveTurn?.transcript.trim() ?? "";

  return (
    <div className="session-shell simple-chat-shell">
      <header className="session-header simple-chat-header">
        <select
          className="text-input select-input simple-chat-model"
          aria-label="Answer model"
          title={`Model for the next answer: ${snapshot.model.id}`}
          value={snapshot.model.id}
          onChange={event => void changeModel(event.currentTarget.value)}
          disabled={changingModel || sending || ending || models.length < 2}
        >
          {modelOptions}
        </select>
      </header>

      {listening.error ? (
        <div className="simple-inline-error" role="alert">
          {listening.error.message}
        </div>
      ) : null}

      <div className="session-body simple-chat-body">
        <div
          className="session-scroll simple-chat-scroll"
          ref={scrollRef}
          onScroll={(event) => {
            const element = event.currentTarget;
            nearBottomRef.current =
              element.scrollHeight - element.scrollTop - element.clientHeight < 72;
          }}
        >
          <div className="session-column simple-chat-column">
            {!snapshot.questions.length && !liveTranscript && !latestDrafts.length ? (
              <div className="simple-chat-empty">
                <strong>Your interview workspace</strong>
                {canListen && <p>Choose Microphone or Speaker and start listening. Finalized speech is sent automatically.</p>}
                <p>Type a question and press Enter to send.</p>
              </div>
            ) : null}
            {snapshot.questions.map((question) => (
              <ChatTurn
                key={question.id}
                question={question}
                active={active}
                sending={sending}
                handleRetry={handleRetry}
              />
            ))}
            {queued.length > 0 && (
              <section className="speech-queue" aria-label="Waiting transcripts">
                <strong role="status">{queued.length} queued</strong>
                {queued.map((item, index) => (
                  <div className="queue-row" key={item.id}>
                    <span>{index + 1}. {item.text}</span>
                    {index > 0 && (
                      <button className="text-button" type="button"
                        aria-label={`Answer next: ${item.text}`}
                        onClick={() => void updateSpeechDraft(item.id, true)}>Answer next</button>
                    )}
                    <button className="text-button" type="button"
                      aria-label={`Remove: ${item.text}`}
                      onClick={() => void updateSpeechDraft(item.id)}>Remove</button>
                  </div>
                ))}
              </section>
            )}
            {latestDrafts.filter((item) => item.held || item.detectedRoute !== "final_transcript").map((item) => (
              <div className="simple-turn" key={item.id}>
                <div className="simple-user-message">
                  <div className="simple-user-text">{item.text}</div>
                  {item.detectedRoute === "joining" ? (
                    <span className="simple-screenshot-note">Listening for more…</span>
                  ) : (
                    <>
                      <span className="simple-screenshot-note">{item.heldReason ?? "Unfinished speech"}</span>
                      <button type="button" className="text-button" onClick={() => void useSpeechDraft(item)}>Edit</button>
                      <button type="button" className="text-button" onClick={() => void updateSpeechDraft(item.id)}>Dismiss</button>
                    </>
                  )}
                </div>
              </div>
            ))}
            {liveTranscript ? (
              <div className="simple-turn">
                <div className="simple-user-message">
                  <div className="simple-user-text">{liveTranscript}</div>
                  <span className="simple-screenshot-note">Listening…</span>
                </div>
              </div>
            ) : null}
          </div>
        </div>
      </div>

      <div
        className="composer simple-composer"
        onDragOver={(event) => event.preventDefault()}
        onDrop={(event) => event.preventDefault()}
      >
        {error ? (
          <p className="form-error" role="alert">
            {error}
          </p>
        ) : null}

        {pendingScreenshot ? (
          <div className="simple-screenshot-strip">
            {screenshotPreviewUrl ? (
              <img
                className="simple-screenshot-thumb"
                src={screenshotPreviewUrl}
                alt="Screenshot preview"
              />
            ) : (
              <div className="simple-screenshot-placeholder">
                {screenshotBusy ? "Capturing…" : "Loading preview…"}
              </div>
            )}
            <div className="simple-screenshot-info">
              <span className="simple-screenshot-title">
                {pendingScreenshot.sourceName}
              </span>
              {!pendingScreenshot.compatible ? (
                <span className="simple-attempt-status is-error">
                  {pendingScreenshot.compatibilityMessage ??
                    "The selected model does not support screenshots."}
                </span>
              ) : null}
            </div>
            <button
              type="button"
              className="text-button"
              disabled={screenshotBusy || sending || ending}
              onClick={() => {
                void removeScreenshot();
              }}
            >
              Remove
            </button>
            <button
              type="button"
              className="text-button"
              disabled={screenshotBusy || sending || ending || active}
              onClick={() => {
                void startScreenshot();
              }}
            >
              Retake
            </button>
          </div>
        ) : null}

        <div className="chat-input-box">
          <textarea
            ref={composerRef}
            className="text-input composer-input simple-composer-input"
            value={draft}
            rows={1}
            placeholder={active ? "Send to interrupt…" : "Ask a question…"}
            aria-label="Message"
            autoComplete="off"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            onChange={(event) => updateDraft(event.currentTarget.value)}
            onPaste={(event) => {
              event.preventDefault();
              const text = event.clipboardData.getData("text/plain");
              if (!text) {
                return;
              }
              const target = event.currentTarget;
              const start = target.selectionStart;
              const end = target.selectionEnd;
              const next = draftRef.current.slice(0, start) + text + draftRef.current.slice(end);
              updateDraft(next);
              const cursor = start + text.length;
              window.requestAnimationFrame(() => {
                target.selectionStart = cursor;
                target.selectionEnd = cursor;
              });
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing || event.keyCode === 229) {
                return;
              }
              if (event.key === "Enter" && !event.shiftKey) {
                event.preventDefault();
                void submitQuestion();
              }
            }}
          />
          <div className="simple-composer-actions">
            <button type="button" className="composer-icon" aria-label="Screenshot"
              title={screenshotShortcut ? `Screenshot (${screenshotShortcut})` : "Screenshot"}
              disabled={ending || paused || screenshotBusy} onClick={() => void startScreenshot()}>
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M4 7h3l2-3h6l2 3h3a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2Z" />
                <circle cx="12" cy="13" r="4" />
              </svg>
            </button>
            <button type="button" className="end-session-button"
              disabled={ending || paused} onClick={() => void handleEndSession()}>
              {ending ? "Ending…" : "End session"}
            </button>
            {isListeningActive && (
              <span className="simple-listening-line" role="status">
                <span className="simple-listening-dot" aria-hidden="true" />
                {listening.state === "listening"
                  ? listening.automation.autoSend ? "Auto-send on" : "Listening"
                  : listening.state === "reconnecting" ? "Reconnecting…" : listening.state === "stopping" ? "Stopping…" : "Connecting…"}
              </span>
            )}
            <span className="composer-spacer" />
            {canListen && (<>
              <select
                className="text-input select-input simple-source-select"
                aria-label="Audio source"
                title="Microphone uses the default input. Speaker captures the default system output."
                value={listening.selectedSourceId === "microphone" ? "microphone" : "speaker"}
                disabled={isListeningActive || sourceBusy || listeningBusy || ending}
                onChange={(event) => {
                  const value = event.currentTarget.value;
                  if (value) {
                    void handleSelectSource(value);
                  }
                }}
              >
                <option value="microphone">Microphone</option>
                <option value="speaker">Speaker</option>
              </select>
              <button
                type="button"
                className="composer-icon listen-icon"
                aria-label={listenLabel}
                title={listenLabel}
                aria-pressed={isListeningActive}
                disabled={ending || listeningBusy || sourceBusy || paused}
                onClick={() => void handleToggleListening()}
              >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  {listening.selectedSourceId === "microphone" ? (
                    <>
                      <rect x="9" y="2" width="6" height="13" rx="3" />
                      <path d="M5 10v2a7 7 0 0 0 14 0v-2M12 19v3" />
                    </>
                  ) : (
                    <path d="M3 9h4l5-5v16l-5-5H3zM16 8a6 6 0 0 1 0 8M19 5a10 10 0 0 1 0 14" />
                  )}
                </svg>
              </button>
            </>)}
            <button
              type="button"
              className="composer-icon message-action"
              aria-label={active ? "Cancel answer" : "Send"}
              title={active ? "Cancel the current answer (Esc)" : "Send (Enter)"}
              disabled={ending || paused || (active ? aborting :
                sending || changingModel || screenshotBusy || !draft.trim() || screenshotBlocksSend)}
              onClick={() => active ? handleAbort() : void submitQuestion()}
            >
              <svg viewBox="0 0 24 24" aria-hidden="true">
                {active
                  ? <rect x="5" y="5" width="14" height="14" rx="2" fill="currentColor" stroke="none" />
                  : <path d="M12 20V4m-7 7 7-7 7 7" />}
              </svg>
            </button>
          </div>
        </div>
      </div>

      {paused ? (
        <div
          className="session-paused-overlay"
          role="dialog"
          aria-modal="true"
          aria-labelledby="session-paused-title"
        >
          <div className="session-paused-card">
            <h2 id="session-paused-title">Session paused</h2>
            {error && <p role="alert">{error}</p>}
            <p className="setup-note">
              Listening was stopped, active answers were canceled, and screenshots were
              cleared. Queued transcripts will continue when you resume.
            </p>
            <button
              type="button"
              className="primary-button"
              onClick={async () => {
                try {
                  const next = await invoke<SessionSnapshot>("set_session_paused", {
                    sessionId: snapshotRef.current.sessionId, paused: false,
                  });
                  applySnapshot(next);
                } catch (caught) {
                  setError(errorText(caught, "Could not resume the session."));
                  return;
                }
                pausedRef.current = false;
                setPaused(false);
                window.setTimeout(() => document.hasFocus() && composerRef.current?.focus(), 0);
              }}
            >
              Resume
            </button>
          </div>
        </div>
      ) : null}
    </div>
  );
}
