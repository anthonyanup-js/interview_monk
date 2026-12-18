import type { ContextScope, InterviewType } from "../types";

interface InterviewStepProps {
  interviewType: InterviewType;
  contextScope: ContextScope;
  language: string;
  savedInterviewType: InterviewType | null;
  savedContextScope: ContextScope | null;
  hasPinnedDocuments: boolean;
  busy: boolean;
  error: string | null;
  onInterviewTypeChange: (value: InterviewType) => void;
  onContextScopeChange: (value: ContextScope) => void;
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

export function InterviewStep({
  interviewType,
  contextScope,
  language,
  savedInterviewType,
  savedContextScope,
  hasPinnedDocuments,
  busy,
  error,
  onInterviewTypeChange,
  onContextScopeChange,
  onBack,
  onContinue,
}: InterviewStepProps) {
  const scopeChanged = savedContextScope !== null && savedContextScope !== contextScope;
  const wideningScope =
    savedContextScope === "problem_only" && contextScope === "interview_context";
  const typeChanged = savedInterviewType !== null && savedInterviewType !== interviewType;

  return (
    <section className="setup-step setup-step-wide" aria-labelledby="interview-title">
      <h1 id="interview-title" tabIndex={-1}>
        Interview setup
      </h1>
      <p className="setup-copy">
        Choose the interview type and context scope for this session. Reviewed texts stay in RAM
        only and are not written to disk.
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

      <p className="setup-note">
        Language: <strong>{language}</strong>. Language selection arrives with listening setup in a
        later phase.
      </p>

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

      <div className="data-flow-note">
        <strong>Problem only:</strong> the reviewed résumé and job description stay in RAM for this
        session but are omitted from answer requests. Another speaker or the user could still
        include personal details in a task. For a personal question in this mode, it is held with
        an option to switch scope explicitly or stay in practice mode. Changes cancel queued sends
        and require review before any wider disclosure. Spoken text never changes scope. Speech
        detection has its own separate history policy in later phases.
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
