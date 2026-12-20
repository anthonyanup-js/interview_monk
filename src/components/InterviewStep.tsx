import type { ReactNode } from "react";
import type {
  ContextScope,
  DetectorMode,
  DetectorSettings,
  InterviewType,
  TranscriptionLanguageConfig,
  TranscriptionModel,
} from "../types";

interface InterviewStepProps {
  interviewType: InterviewType;
  contextScope: ContextScope;
  transcription: TranscriptionLanguageConfig;
  detection: DetectorSettings;
  savedInterviewType: InterviewType | null;
  savedContextScope: ContextScope | null;
  savedTranscription: TranscriptionLanguageConfig | null;
  savedDetection: DetectorSettings | null;
  hasGeminiKey: boolean;
  detectionKeyField: ReactNode;
  hasPinnedDocuments: boolean;
  busy: boolean;
  error: string | null;
  onInterviewTypeChange: (value: InterviewType) => void;
  onContextScopeChange: (value: ContextScope) => void;
  onTranscriptionChange: (value: TranscriptionLanguageConfig) => void;
  onDetectionChange: (value: DetectorSettings) => void;
  onBack: () => void;
  onContinue: () => void;
}

const INTERVIEW_TYPES: ReadonlyArray<{
  value: InterviewType;
  name: string;
  description: string;
}> = [
  {
    value: "coding",
    name: "Coding",
    description:
      "Algorithm and coding problems with code answers. Problem only is recommended for self-contained exercises.",
  },
  {
    value: "technical",
    name: "Technical",
    description: "Technical concepts, systems, debugging, and role-specific questions.",
  },
  {
    value: "hr_behavioral",
    name: "HR/Behavioral",
    description: "Behavioral and background questions with concise, structured answers.",
  },
  {
    value: "custom",
    name: "Custom",
    description: "A mixed or custom interview format.",
  },
];

export const MULTILINGUAL_HINT_OPTIONS: ReadonlyArray<{ code: string; name: string }> = [
  { code: "af", name: "Afrikaans" },
  { code: "ar", name: "Arabic" },
  { code: "be", name: "Belarusian" },
  { code: "bn", name: "Bengali" },
  { code: "bs", name: "Bosnian" },
  { code: "bg", name: "Bulgarian" },
  { code: "ca", name: "Catalan" },
  { code: "zh-HK", name: "Chinese (Cantonese, Traditional)" },
  { code: "zh-CN", name: "Chinese (Mandarin, Simplified)" },
  { code: "hr", name: "Croatian" },
  { code: "cs", name: "Czech" },
  { code: "da", name: "Danish" },
  { code: "nl", name: "Dutch" },
  { code: "en", name: "English" },
  { code: "et", name: "Estonian" },
  { code: "fi", name: "Finnish" },
  { code: "nl-BE", name: "Flemish" },
  { code: "fr", name: "French" },
  { code: "gl", name: "Galician" },
  { code: "de", name: "German" },
  { code: "el", name: "Greek" },
  { code: "gu", name: "Gujarati" },
  { code: "he", name: "Hebrew" },
  { code: "hi", name: "Hindi" },
  { code: "hu", name: "Hungarian" },
  { code: "id", name: "Indonesian" },
  { code: "it", name: "Italian" },
  { code: "ja", name: "Japanese" },
  { code: "kn", name: "Kannada" },
  { code: "ko", name: "Korean" },
  { code: "lv", name: "Latvian" },
  { code: "lt", name: "Lithuanian" },
  { code: "mk", name: "Macedonian" },
  { code: "ms", name: "Malay" },
  { code: "mr", name: "Marathi" },
  { code: "no", name: "Norwegian" },
  { code: "fa", name: "Persian" },
  { code: "pl", name: "Polish" },
  { code: "pt", name: "Portuguese" },
  { code: "ro", name: "Romanian" },
  { code: "ru", name: "Russian" },
  { code: "sr", name: "Serbian" },
  { code: "sk", name: "Slovak" },
  { code: "sl", name: "Slovenian" },
  { code: "es", name: "Spanish" },
  { code: "sv", name: "Swedish" },
  { code: "tl", name: "Tagalog" },
  { code: "ta", name: "Tamil" },
  { code: "te", name: "Telugu" },
  { code: "th", name: "Thai" },
  { code: "tr", name: "Turkish" },
  { code: "uk", name: "Ukrainian" },
  { code: "vi", name: "Vietnamese" },
  { code: "xh", name: "Xhosa" },
  { code: "zu", name: "Zulu" },
];

function typeLabel(value: InterviewType): string {
  switch (value) {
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

function transcriptionLabel(config: TranscriptionLanguageConfig): string {
  if (config.model === "english") {
    return "English";
  }
  if (config.hints.length === 0) {
    return "Multilingual (auto-detect)";
  }
  const names = config.hints.map(
    (code) =>
      MULTILINGUAL_HINT_OPTIONS.find((option) => option.code === code)?.name ?? code,
  );
  return `Multilingual (${names.join(", ")})`;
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

export function InterviewStep({
  interviewType,
  contextScope,
  transcription,
  detection,
  savedInterviewType,
  savedContextScope,
  savedTranscription,
  savedDetection,
  hasGeminiKey,
  detectionKeyField,
  hasPinnedDocuments,
  busy,
  error,
  onInterviewTypeChange,
  onContextScopeChange,
  onTranscriptionChange,
  onDetectionChange,
  onBack,
  onContinue,
}: InterviewStepProps) {
  const scopeChanged = savedContextScope !== null && savedContextScope !== contextScope;
  const wideningScope =
    savedContextScope === "problem_only" && contextScope === "interview_context";
  const typeChanged = savedInterviewType !== null && savedInterviewType !== interviewType;
  const transcriptionChanged =
    savedTranscription !== null &&
    (savedTranscription.model !== transcription.model ||
      savedTranscription.hints.join(",") !== transcription.hints.join(","));

  const setModel = (model: TranscriptionModel) => {
    onTranscriptionChange({
      model,
      hints: model === "english" ? [] : transcription.hints,
    });
  };

  const toggleHint = (code: string, checked: boolean) => {
    const next = checked
      ? [...transcription.hints, code]
      : transcription.hints.filter((entry) => entry !== code);
    onTranscriptionChange({
      model: "multilingual",
      hints: next,
    });
  };

  return (
    <section className="setup-step setup-step-wide" aria-labelledby="interview-title">
      <h1 id="interview-title" tabIndex={-1}>
        Interview setup
      </h1>
      <p className="setup-copy">
        Choose the interview type, transcription language, and context scope for this session.
        Reviewed texts stay in RAM only and are not written to disk.
      </p>

      <div className="form-section">
        <span className="field-label" id="interview-type-label">
          Interview type
        </span>
        <div
          className="provider-options"
          role="radiogroup"
          aria-labelledby="interview-type-label"
        >
          {INTERVIEW_TYPES.map((option) => {
            const selected = interviewType === option.value;
            return (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={selected}
                className={`provider-option${selected ? " is-selected" : ""}`}
                disabled={busy}
                onClick={() => onInterviewTypeChange(option.value)}
              >
                <span className="provider-name">{option.name}</span>
                <span className="provider-description">{option.description}</span>
              </button>
            );
          })}
        </div>
      </div>

      <div className="form-section">
        <span className="field-label" id="transcription-language-label">
          Transcription language
        </span>
        <div
          className="provider-options"
          role="radiogroup"
          aria-labelledby="transcription-language-label"
        >
          <button
            type="button"
            role="radio"
            aria-checked={transcription.model === "english"}
            className={`provider-option${transcription.model === "english" ? " is-selected" : ""}`}
            disabled={busy}
            onClick={() => setModel("english")}
          >
            <span className="provider-name">English</span>
            <span className="provider-description">
              Deepgram Flux English model (flux-general-en). No language hints are sent.
            </span>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={transcription.model === "multilingual"}
            className={`provider-option${transcription.model === "multilingual" ? " is-selected" : ""}`}
            disabled={busy}
            onClick={() => setModel("multilingual")}
          >
            <span className="provider-name">Multilingual</span>
            <span className="provider-description">
              Deepgram Flux multilingual model (flux-general-multi), with optional supported
              language hints. With no hints selected, the spoken language is auto-detected.
            </span>
          </button>
        </div>
        <p className="setup-note">
          Current transcription language: <strong>{transcriptionLabel(transcription)}</strong>.
          The chosen language settings are sent to Deepgram while listening is active. The
          reviewed résumé, job description, and local glossary are never sent to Deepgram.
        </p>
        {transcription.model === "multilingual" ? (
          <details className="language-hints">
            <summary>
              Language hints ({transcription.hints.length} selected; none means auto-detect)
            </summary>
            <div className="language-hint-grid">
              {MULTILINGUAL_HINT_OPTIONS.map((option) => {
                const checked = transcription.hints.includes(option.code);
                return (
                  <label className="review-check language-hint-option" key={option.code}>
                    <input
                      type="checkbox"
                      checked={checked}
                      disabled={busy}
                      onChange={(event) => toggleHint(option.code, event.currentTarget.checked)}
                    />
                    {option.name} ({option.code})
                  </label>
                );
              })}
            </div>
            {transcription.hints.length > 0 ? (
              <button
                type="button"
                className="text-button"
                disabled={busy}
                onClick={() =>
                  onTranscriptionChange({
                    model: "multilingual",
                    hints: [],
                  })
                }
              >
                Clear hints (auto-detect)
              </button>
            ) : null}
          </details>
        ) : null}
      </div>

      <div className="form-section">
        <span className="field-label" id="context-scope-label">
          Context scope
        </span>
        <div
          className="scope-options"
          role="radiogroup"
          aria-labelledby="context-scope-label"
        >
          <button
            type="button"
            role="radio"
            aria-checked={contextScope === "interview_context"}
            className={`provider-option${contextScope === "interview_context" ? " is-selected" : ""}`}
            disabled={busy}
            onClick={() => onContextScopeChange("interview_context")}
          >
            <span className="provider-name">Interview context</span>
            <span className="provider-description">
              Includes the reviewed résumé and job description with approved answer requests.
            </span>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={contextScope === "problem_only"}
            className={`provider-option${contextScope === "problem_only" ? " is-selected" : ""}`}
            disabled={busy}
            onClick={() => onContextScopeChange("problem_only")}
          >
            <span className="provider-name">Problem only</span>
            <span className="provider-description">
              For self-contained exercises. Omits both documents, their indexes, personal facts,
              and notes from answer requests. Sends only the active problem, its explicitly
              related material, coding preferences, and trusted instructions.
            </span>
          </button>
        </div>
      </div>

      {interviewType === "coding" ? (
        <p className="setup-note">
          Recommended for Coding: select Problem only for self-contained exercises.
        </p>
      ) : null}

      <div className="form-section">
        <span className="field-label" id="detection-mode-label">
          Speech detection and Auto-send
        </span>
        <div
          className="provider-options"
          role="radiogroup"
          aria-labelledby="detection-mode-label"
        >
          {(
            [
              {
                value: "local_only",
                name: "Local only",
                description:
                  "Deterministic local rules approve only clear, self-contained speech. Ambiguous or incomplete speech stays in manual review. No Google Decisions requests are made.",
              },
              {
                value: "hybrid",
                name: "Hybrid",
                description:
                  "Fast local rules approve a narrow set of simple concept questions. Other complete requests use one Google Decisions request with compact local context; unavailable evidence holds the draft for review.",
              },
              {
                value: "google_decisions",
                name: "Google Decisions",
                description:
                  "Every final speech group is evaluated by Gemini Decisions with eligible history within its budget. Requires explicit opt-in and a saved Gemini key.",
              },
            ] as const
          ).map((option) => (
            <button
              key={option.value}
              type="button"
              role="radio"
              aria-checked={detection.mode === option.value}
              className={`provider-option${detection.mode === option.value ? " is-selected" : ""}`}
              disabled={busy}
              onClick={() => {
                onDetectionChange({
                  ...detection,
                  mode: option.value,
                  googleOptIn: option.value === "local_only" ? false : detection.googleOptIn,
                  shortPause:
                    option.value === "google_decisions" ? false : detection.shortPause,
                });
              }}
            >
              <span className="provider-name">{option.name}</span>
              <span className="provider-description">{option.description}</span>
            </button>
          ))}
        </div>
        {detection.mode !== "local_only" ? (
          <>
            <div className="data-flow-note">
              <strong>Google Decisions data flow:</strong> With Auto-send on and active listening,
              Google Decisions receives eligible chat text, saved I said… notes, completed
              suggestions, pending speech and the latest speech. That can include earlier
              OpenRouter replies and personal details repeated in chat. Original résumé/JD
              documents, project indexes, keys, raw audio and images are not sent. Refusing or
              failing this route holds speech for manual review; it never falls back to local
              approval.
            </div>
            <label className="review-check">
              <input
                type="checkbox"
                checked={detection.googleOptIn}
                disabled={busy}
                onChange={(event) =>
                  onDetectionChange({
                    ...detection,
                    googleOptIn: event.currentTarget.checked,
                  })
                }
              />
              I explicitly opt in to sending eligible chat text to Google Decisions for this
              session
            </label>
          </>
        ) : null}
        <label className="field-label" htmlFor="detector-model">
          Gemini Decision model (independent of the answer model)
          <input
            id="detector-model"
            className="text-input"
            type="text"
            list="detector-model-options"
            value={detection.model}
            disabled={busy}
            maxLength={80}
            onChange={(event) =>
              onDetectionChange({ ...detection, model: event.currentTarget.value })
            }
          />
          <datalist id="detector-model-options">
            <option value="gemini-decision-1" />
            <option value="gemini-decision-2" />
          </datalist>
        </label>
        <label className="review-check">
          <input
            type="checkbox"
            checked={detection.shortPause && detection.mode !== "google_decisions"}
            disabled={busy || detection.mode === "google_decisions"}
            onChange={(event) =>
              onDetectionChange({
                ...detection,
                shortPause: event.currentTarget.checked,
              })
            }
          />
          Short pause for simple questions (40 ms fast-rule guard in Local only or Hybrid;
          standard 180 ms otherwise)
        </label>
        <p className="setup-note">
          Standard pause allowance is 180 ms. The short guard applies only to a fast-rule match on
          a natural final following an identical eager snapshot with no resumption. A speaker may
          add constraints after pausing. Initial thresholds are 0.85 for intent, completion and
          reference confidence on gemini-decision-1. Speech paused for review needs manual Send or
          Edit.
        </p>
        {detection.mode !== "local_only" && !hasGeminiKey ? (
          <p className="setup-warning" role="note">
            No Gemini key is saved. Add one below before continuing to opt in to Google Decisions.
          </p>
        ) : null}
        {detectionKeyField}
        {savedDetection &&
        (savedDetection.mode !== detection.mode ||
          savedDetection.model !== detection.model ||
          savedDetection.googleOptIn !== detection.googleOptIn ||
          savedDetection.shortPause !== detection.shortPause) ? (
          <p className="setup-warning" role="status">
            Detection changes from {detectorModeLabel(savedDetection.mode)} to{" "}
            {detectorModeLabel(detection.mode)}. In the session, changing detector mode or settings
            invalidates old automatic work and requires fresh speech; it never releases held
            drafts.
          </p>
        ) : null}
      </div>

      <div className="data-flow-note">
        <strong>Problem only:</strong> the reviewed résumé and job description stay in RAM for this
        session but are omitted from answer requests. Another speaker or the user could still
        include personal details in a task. For a personal question in this mode, it is held with
        an option to switch scope explicitly or stay in practice mode. Changes cancel queued sends
        and require review before any wider disclosure. Spoken text never changes scope. Speech
        detection uses its own separate history and consent policy: Google Decisions receives
        only eligible chat records listed in its notice, never the original résumé/JD documents
        or project indexes, and spoken words never operate the app or grant permissions.
      </div>

      {scopeChanged ? (
        <p className="setup-warning" role="status">
          Changing scope cancels queued sends and requires review before any wider disclosure.
          {wideningScope && hasPinnedDocuments
            ? " Switching to Interview context widens disclosure: you will review both texts again before continuing."
            : ""}
        </p>
      ) : null}

      {typeChanged ? (
        <p className="setup-note" role="status">
          The interview type will change from{" "}
          {savedInterviewType ? typeLabel(savedInterviewType) : ""} to {typeLabel(interviewType)}.
        </p>
      ) : null}

      {transcriptionChanged && savedTranscription ? (
        <p className="setup-note" role="status">
          The transcription language will change from{" "}
          {transcriptionLabel(savedTranscription)} to {transcriptionLabel(transcription)}.
        </p>
      ) : null}

      {error ? (
        <p className="form-error" role="alert">
          {error}
        </p>
      ) : null}

      <div className="step-actions">
        <button type="button" className="secondary-button" disabled={busy} onClick={onBack}>
          Back
        </button>
        <button
          type="button"
          className="primary-button"
          disabled={busy}
          onClick={onContinue}
        >
          {busy ? "Saving..." : "Continue"}
        </button>
      </div>
    </section>
  );
}
