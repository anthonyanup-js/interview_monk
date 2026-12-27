import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import type {
  AnswerProvider,
  CatalogErrorInfo,
  CatalogResponse,
  ModelInfo,
  SetupSnapshot,
  VisionCapability,
} from "../types";

interface ModelsStepProps {
  provider: AnswerProvider;
  snapshot: SetupSnapshot;
  initialSelectedModelId: string | null;
  onBack: () => void;
  onEditKey: () => void;
  onReady: (modelId: string) => Promise<string | null>;
}

type VisionFilter = "all" | VisionCapability;

let nextCatalogOperationId = 1;

function reserveCatalogOperationId(): number {
  const id = nextCatalogOperationId;
  nextCatalogOperationId += 1;
  if (nextCatalogOperationId > Number.MAX_SAFE_INTEGER) {
    nextCatalogOperationId = 1;
  }
  return id;
}

function providerLabel(provider: AnswerProvider): string {
  return provider === "openrouter" ? "OpenRouter" : "Google Gemini";
}

function visionLabel(vision: VisionCapability): string {
  switch (vision) {
    case "supported":
      return "Vision: Supported";
    case "unsupported":
      return "Vision: Not supported";
    default:
      return "Vision: Unknown";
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

function formatModalities(model: ModelInfo): string {
  if (model.inputModalities.length === 0 && model.outputModalities.length === 0) {
    return "Modalities not reported";
  }
  const input =
    model.inputModalities.length > 0 ? model.inputModalities.join(", ") : "not reported";
  const output =
    model.outputModalities.length > 0 ? model.outputModalities.join(", ") : "not reported";
  return `Input: ${input} · Output: ${output}`;
}

function formatOptions(options: string[]): string {
  if (options.length === 0) {
    return "Options not reported";
  }
  if (options.length <= 6) {
    return `Options: ${options.join(", ")}`;
  }
  return `Options: ${options.slice(0, 6).join(", ")} +${options.length - 6} more`;
}

export function ModelsStep({
  provider,
  snapshot,
  initialSelectedModelId,
  onBack,
  onEditKey,
  onReady,
}: ModelsStepProps) {
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<CatalogErrorInfo | null>(null);
  const [search, setSearch] = useState("");
  const [visionFilter, setVisionFilter] = useState<VisionFilter>("all");
  const [selectedId, setSelectedId] = useState<string | null>(initialSelectedModelId);
  const [selecting, setSelecting] = useState(false);
  const [selectError, setSelectError] = useState<string | null>(null);
  const [requestVersion, setRequestVersion] = useState(0);
  const refreshRef = useRef(false);
  const requestSeqRef = useRef(0);
  const searchRef = useRef<HTMLInputElement>(null);
  const credentialRevision = snapshot.credentialRevisions[provider];
  const setupGeneration = snapshot.setupGeneration;

  useEffect(() => {
    let cancelled = false;
    const seq = requestSeqRef.current + 1;
    requestSeqRef.current = seq;
    const operationId = reserveCatalogOperationId();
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
        } else {
          setModels(response.models);
          setError(null);
          setSelectedId((current) =>
            current && response.models.some((model) => model.id === current) ? current : null,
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

  const handleRefresh = () => {
    refreshRef.current = true;
    setRequestVersion((value) => value + 1);
  };

  const handleChooseAnother = () => {
    if (models.length > 0) {
      setError(null);
      if (document.hasFocus()) searchRef.current?.focus();
    } else {
      onBack();
    }
  };

  const handleContinue = async () => {
    if (!selectedId || selecting) {
      return;
    }
    setSelecting(true);
    setSelectError(null);
    try {
      const message = await onReady(selectedId);
      if (message) {
        setSelectError(message);
      }
    } finally {
      setSelecting(false);
    }
  };

  const query = search.trim().toLowerCase();
  const filtered = models.filter((model) => {
    if (visionFilter !== "all" && model.vision !== visionFilter) {
      return false;
    }
    if (query.length === 0) {
      return true;
    }
    return (
      model.name.toLowerCase().includes(query) || model.id.toLowerCase().includes(query)
    );
  });

  return (
    <section className="setup-step setup-step-wide" aria-labelledby="models-title">
      <div className="setup-step-header">
        <div>
          <h1 id="models-title">Choose a model</h1>
          <p className="setup-copy">
            {providerLabel(provider)} · text-output models only. Model discovery does not guarantee
            access to a particular model. The model-list request and key authorization are sent to{" "}
            {providerLabel(provider)} during selection or explicit refresh.
          </p>
        </div>
        <button type="button" className="text-button" disabled={selecting} onClick={onBack}>
          Back
        </button>
      </div>

      <div className="model-toolbar">
        <label className="field-label model-search-label" htmlFor="model-search">
          Search
          <input
            ref={searchRef}
            id="model-search"
            className="text-input"
            type="search"
            value={search}
            onChange={(event) => setSearch(event.currentTarget.value)}
            placeholder="Search models"
            autoComplete="off"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            autoFocus={document.hasFocus()}
          />
        </label>
        <label className="field-label model-filter-label" htmlFor="vision-filter">
          Vision capability
          <select
            id="vision-filter"
            className="text-input select-input"
            value={visionFilter}
            onChange={(event) => setVisionFilter(event.currentTarget.value as VisionFilter)}
          >
            <option value="all">All</option>
            <option value="supported">Supported</option>
            <option value="unsupported">Not supported</option>
            <option value="unknown">Unknown</option>
          </select>
        </label>
        <button
          type="button"
          className="text-button model-refresh"
          onClick={handleRefresh}
          disabled={loading}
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
            <button type="button" className="text-button" onClick={onEditKey}>
              Edit key
            </button>
            <button type="button" className="text-button" onClick={handleChooseAnother}>
              Choose another model
            </button>
          </div>
        </div>
      ) : null}

      {provider === "gemini" && (initialSelectedModelId === "gemini-2.5-flash" ||
        /^(?:gemini[- ]?)?2\.5(?:[- ]flash)?$/.test(query)) && (
        <p className="setup-note" role="status">
          Google deprecated Gemini 2.5 Flash and redirects it to Gemini 3.5 Flash-Lite
          at the replacement model’s rates. Clear the search to choose another model.
        </p>
      )}

      {!loading && !error && filtered.length === 0 ? (
        <p className="setup-note">
          {models.length === 0
            ? "No compatible text-output models were returned."
            : "No models match the current search and vision filter."}
        </p>
      ) : null}

      {filtered.length > 0 ? (
        <ul className="model-list" aria-label="Available models">
          {filtered.map((model) => {
            const selected = selectedId === model.id;
            return (
              <li key={model.id}>
                <button
                  type="button"
                  className={`model-option${selected ? " is-selected" : ""}`}
                  aria-pressed={selected}
                  onClick={() => setSelectedId(model.id)}
                >
                  <span className="model-option-head">
                    <span className="model-name">{model.name}</span>
                    <span className="model-badge">{visionLabel(model.vision)}</span>
                  </span>
                  <span className="model-id">{model.id}</span>
                  <span className="model-meta">
                    Context: {formatTokens(model.contextLength)} · Max output:{" "}
                    {formatTokens(model.maxOutputTokens)} · {formatModalities(model)}
                  </span>
                  <span className="model-meta" title={model.supportedOptions.join(", ")}>
                    {formatOptions(model.supportedOptions)}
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
        <button type="button" className="secondary-button" disabled={selecting} onClick={onBack}>
          Back
        </button>
        <button
          type="button"
          className="primary-button"
          disabled={!selectedId || loading || selecting || Boolean(error)}
          onClick={() => {
            void handleContinue();
          }}
        >
          {selecting ? "Saving..." : "Continue"}
        </button>
      </div>
    </section>
  );
}
