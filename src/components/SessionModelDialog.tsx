import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import type {
  AnswerProvider,
  CatalogErrorInfo,
  CatalogResponse,
  ModelInfo,
  SessionSnapshot,
  VisionCapability,
} from "../types";

interface SessionModelDialogProps {
  sessionId: number;
  provider: AnswerProvider;
  setupGeneration: number;
  credentialRevision: number;
  currentModelId: string;
  baseRevision: number;
  onClose: () => void;
  onSelected: (snapshot: SessionSnapshot) => void;
}

let nextSessionCatalogOperationId = 1;

function reserveOperationId(): number {
  const id = nextSessionCatalogOperationId;
  nextSessionCatalogOperationId += 1;
  if (nextSessionCatalogOperationId > Number.MAX_SAFE_INTEGER) {
    nextSessionCatalogOperationId = 1;
  }
  return id;
}

function providerLabel(provider: AnswerProvider): string {
  return provider === "openrouter" ? "OpenRouter" : "Google Gemini";
}

function visionLabel(vision: VisionCapability): string {
  switch (vision) {
    case "supported":
      return "Vision supported";
    case "unsupported":
      return "Vision not supported";
    default:
      return "Vision unknown";
  }
}

function formatTokens(value: number | null): string {
  if (value === null) {
    return "Unknown";
  }
  if (value >= 1_000_000) {
    return `${Number((value / 1_000_000).toFixed(1))}M`;
  }
  if (value >= 1_000) {
    return `${Number((value / 1_000).toFixed(1))}K`;
  }
  return String(value);
}

export function SessionModelDialog({
  sessionId,
  provider,
  setupGeneration,
  credentialRevision,
  currentModelId,
  baseRevision,
  onClose,
  onSelected,
}: SessionModelDialogProps) {
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<CatalogErrorInfo | null>(null);
  const [search, setSearch] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(currentModelId);
  const [selecting, setSelecting] = useState(false);
  const [selectError, setSelectError] = useState<string | null>(null);
  const [requestVersion, setRequestVersion] = useState(0);
  const refreshRef = useRef(false);
  const requestSeqRef = useRef(0);
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let cancelled = false;
    const seq = requestSeqRef.current + 1;
    requestSeqRef.current = seq;
    const operationId = reserveOperationId();
    const refresh = refreshRef.current;
    refreshRef.current = false;

    setLoading(true);
    setError(null);
    setSelectError(null);

    const run = async () => {
      try {
        const response = await invoke<CatalogResponse>("discover_models", {
          provider,
          refresh,
          operationId,
        });
        if (cancelled || seq !== requestSeqRef.current) {
          return;
        }
        const fresh =
          !response.stale &&
          response.provider === provider &&
          response.operationId === operationId &&
          response.setupGeneration === setupGeneration &&
          response.credentialRevision === credentialRevision;
        if (!fresh) {
          return;
        }
        if (response.error) {
          setError(response.error);
          setModels([]);
        } else {
          setModels(response.models);
          setError(null);
          setSelectedId((current) =>
            current && response.models.some((model) => model.id === current)
              ? current
              : response.models[0]?.id ?? null,
          );
        }
        setLoading(false);
      } catch {
        if (!cancelled && seq === requestSeqRef.current) {
          setError({
            code: "request_failed",
            message: "The model catalog request failed.",
          });
          setLoading(false);
        }
      }
    };
    void run();

    return () => {
      cancelled = true;
      void invoke("cancel_catalog_discovery", { provider, operationId }).catch(() => {});
    };
  }, [credentialRevision, provider, requestVersion, setupGeneration]);

  useEffect(() => {
    const timer = window.setTimeout(() => searchRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, []);

  const handleRefresh = () => {
    refreshRef.current = true;
    setRequestVersion((value) => value + 1);
  };

  const handleChoose = async () => {
    if (!selectedId || selecting) {
      return;
    }
    setSelecting(true);
    setSelectError(null);
    try {
      const next = await invoke<SessionSnapshot>("set_session_model", {
        sessionId,
        modelId: selectedId,
        baseRevision,
      });
      onSelected(next);
    } catch (error: unknown) {
      setSelectError(
        typeof error === "string" && error.trim().length > 0
          ? error
          : "The model could not be selected.",
      );
    } finally {
      setSelecting(false);
    }
  };

  const query = search.trim().toLowerCase();
  const filtered = models.filter((model) => {
    if (query.length === 0) {
      return true;
    }
    return (
      model.name.toLowerCase().includes(query) || model.id.toLowerCase().includes(query)
    );
  });

  return (
    <div
      className="modal-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !selecting) {
          onClose();
        }
      }}
    >
      <div
        className="session-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="session-model-title"
        data-escape-owner
      >
        <div className="session-dialog-header">
          <div>
            <h2 id="session-model-title">Choose another model</h2>
            <p className="setup-note">
              {providerLabel(provider)} · Future answer requests use the chosen model. The active
              attempt, if any, stays bound to its original snapshot.
            </p>
          </div>
          <button type="button" className="text-button" disabled={selecting} onClick={onClose}>
            Close
          </button>
        </div>

        <div className="model-toolbar">
          <label className="field-label model-search-label" htmlFor="session-model-search">
            Search
            <input
              ref={searchRef}
              id="session-model-search"
              className="text-input"
              type="search"
              value={search}
              onChange={(event) => setSearch(event.currentTarget.value)}
              placeholder="Search models"
              autoComplete="off"
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
            />
          </label>
          <button
            type="button"
            className="text-button model-refresh"
            onClick={handleRefresh}
            disabled={loading || selecting}
          >
            Refresh
          </button>
        </div>

        {loading ? (
          <p className="setup-note" role="status">
            Loading models…
          </p>
        ) : null}

        {error ? (
          <div className="catalog-error" role="alert">
            <p className="form-error">{error.message}</p>
            <div className="step-actions">
              <button type="button" className="text-button" onClick={handleRefresh}>
                Refresh
              </button>
              <button type="button" className="text-button" onClick={onClose}>
                Close
              </button>
            </div>
            <p className="setup-note">
              Model-list requests go to {providerLabel(provider)} with the saved key as
              authorization. End the session to edit keys.
            </p>
          </div>
        ) : null}

        {!loading && !error && filtered.length === 0 ? (
          <p className="setup-note">No models match the current search.</p>
        ) : null}

        {!loading && !error && filtered.length > 0 ? (
          <ul className="model-list session-model-list" aria-label="Available models">
            {filtered.map((model) => {
              const selected = selectedId === model.id;
              return (
                <li key={model.id}>
                  <button
                    type="button"
                    className={`model-option${selected ? " is-selected" : ""}`}
                    aria-pressed={selected}
                    disabled={selecting}
                    onClick={() => setSelectedId(model.id)}
                  >
                    <span className="model-option-head">
                      <span className="model-name">{model.name}</span>
                      <span className="model-badge">{visionLabel(model.vision)}</span>
                    </span>
                    <span className="model-id">{model.id}</span>
                    <span className="model-meta">
                      Context: {formatTokens(model.contextLength)} · Max output:{" "}
                      {formatTokens(model.maxOutputTokens)}
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        ) : null}

        {selectError ? (
          <p className="form-error" role="alert">
            {selectError}
          </p>
        ) : null}

        <div className="step-actions">
          <button type="button" className="secondary-button" disabled={selecting} onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="primary-button"
            disabled={!selectedId || loading || selecting || Boolean(error)}
            onClick={() => {
              void handleChoose();
            }}
          >
            {selecting ? "Saving..." : "Use this model"}
          </button>
        </div>
      </div>
    </div>
  );
}
