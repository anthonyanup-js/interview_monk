import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { CredentialField, maskAllSecrets } from "./CredentialField";
import type { CredentialFieldHandle } from "./CredentialField";
import { ModelsStep } from "./ModelsStep";
import { Welcome } from "./Welcome";
import type {
  AnswerProvider,
  CredentialService,
  SetupSnapshot,
  UsernameCheckResponse,
} from "../types";

type SetupStep = "username" | "confirm" | "deepgram" | "provider" | "models" | "ready";

interface PendingNewProfile {
  username: string;
  displayName: string;
}

interface SetupFlowProps {
  focusSignal: number;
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

export function SetupFlow({ focusSignal }: SetupFlowProps) {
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

  const mountedRef = useRef(true);
  const usernameSeqRef = useRef(0);
  const usernameInFlightRef = useRef(false);
  const activationSeqRef = useRef(0);
  const activationInFlightRef = useRef(false);
  const usernameInputRef = useRef<HTMLInputElement>(null);
  const confirmContinueRef = useRef<HTMLButtonElement>(null);
  const deepgramRef = useRef<CredentialFieldHandle>(null);
  const providerRef = useRef<CredentialFieldHandle>(null);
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
    const readyIndex = history.lastIndexOf("ready");
    if (readyIndex >= 0) {
      setHistory(history.slice(0, readyIndex));
    } else {
      setHistory([...history, "models"]);
    }
    setStep("ready");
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
    if (fieldBusy) {
      return;
    }
    maskAllSecrets();
    clearStepMessages();
    setAnswerEditing(false);
    const current = snapshotRef.current;
    const provider = current?.selectedProvider ?? null;
    setHistory([...history, "ready"]);
    if (current && provider && current.keys[provider]) {
      setStep("models");
    } else {
      setAnswerEditing(true);
      setStep("provider");
    }
  };

  const renderReady = (ready: SetupSnapshot) => {
    if (!ready.profile) {
      return null;
    }
    const provider = ready.selectedProvider;
    const model = ready.selectedModel;
    return (
      <section className="setup-step setup-step-wide ready-step" aria-labelledby="ready-title">
        <h1 id="ready-title" ref={readyHeadingRef} tabIndex={-1}>
          Setup ready
        </h1>
        <p className="setup-copy">
          Your profile, saved keys, provider, and model are ready for the chat phases. Session
          content is not written to disk.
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
            Choose where approved answer requests will go in later phases. Keys are stored in this
            login's OS credential vault.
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
            authorization. For each approved answer attempt in later phases, it receives interview
            type, answer settings, the current question, scoped history, reviewed résumé and job
            description text, corrections, notes, and only a screenshot you explicitly send.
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

      {step === "ready" && snapshot ? renderReady(snapshot) : null}
    </div>
  );
}
