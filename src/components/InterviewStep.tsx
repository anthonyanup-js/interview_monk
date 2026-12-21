import type { InterviewType } from "../types";

interface InterviewStepProps {
  interviewType: InterviewType;
  savedInterviewType: InterviewType | null;
  busy: boolean;
  error: string | null;
  onInterviewTypeChange: (value: InterviewType) => void;
  onBack: () => void;
  onContinue: () => void;
}

const INTERVIEW_TYPES: ReadonlyArray<{
  value: InterviewType;
  name: string;
  description: string;
}> = [
  {
    value: "technical",
    name: "Technical",
    description: "Technical concepts, coding, system design and role-specific questions.",
  },
  {
    value: "hr_behavioral",
    name: "HR",
    description: "Behavioral, career and background questions.",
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
  savedInterviewType,
  busy,
  error,
  onInterviewTypeChange,
  onBack,
  onContinue,
}: InterviewStepProps) {
  const typeChanged = savedInterviewType !== null && savedInterviewType !== interviewType;

  return (
    <section className="setup-step setup-step-wide" aria-labelledby="interview-title">
      <h1 id="interview-title" tabIndex={-1}>
        Interview setup
      </h1>
      <p className="setup-copy">
        Choose the interview type. English transcription and automatic speech answers are used.
        Reviewed texts stay in RAM only.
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

      <p className="setup-note">Finalized speech is sent automatically to the selected answer model.</p>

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
          Continue
        </button>
      </div>
    </section>
  );
}
