import { DocumentCard } from "./DocumentCard";

interface DocumentsStepProps {
  resumeText: string;
  jobDescriptionText: string;
  resumeSourceLabel: string | null;
  jdSourceLabel: string | null;
  resumeError: string | null;
  jdError: string | null;
  resumeExtracting: boolean;
  jdExtracting: boolean;
  resumeReviewed: boolean;
  jdReviewed: boolean;
  resumePinned: boolean;
  jdPinned: boolean;
  busy: boolean;
  navigationDisabled: boolean;
  error: string | null;
  canContinue: boolean;
  onResumeTextChange: (value: string) => void;
  onJdTextChange: (value: string) => void;
  onResumeFile: (file: File) => void;
  onJdFile: (file: File) => void;
  onResumeReviewedChange: (reviewed: boolean) => void;
  onJdReviewedChange: (reviewed: boolean) => void;
  onBack: () => void;
  onContinue: () => void;
}

export function DocumentsStep({
  resumeText,
  jobDescriptionText,
  resumeSourceLabel,
  jdSourceLabel,
  resumeError,
  jdError,
  resumeExtracting,
  jdExtracting,
  resumeReviewed,
  jdReviewed,
  resumePinned,
  jdPinned,
  busy,
  navigationDisabled,
  error,
  canContinue,
  onResumeTextChange,
  onJdTextChange,
  onResumeFile,
  onJdFile,
  onResumeReviewedChange,
  onJdReviewedChange,
  onBack,
  onContinue,
}: DocumentsStepProps) {
  return (
    <section className="setup-step setup-step-wide" aria-labelledby="documents-title">
      <h1 id="documents-title" tabIndex={-1}>
        Résumé and job description
      </h1>
      <p className="setup-copy">
        Collect the résumé and job description separately. Paste text or choose a local TXT, text
        PDF, or DOCX file. Extraction happens locally in memory; original file bytes are released,
        and scripts, macros, external relationships, and remote resources are ignored. Both
        reviewed texts are required for the session. After review, local summaries are created for
        each answer and the originals stay in RAM for source references.
      </p>

      <div className="document-grid">
        <DocumentCard
          id="resume"
          label="Résumé"
          description="Text PDF, DOCX, TXT, or pasted text."
          placeholder="Paste the résumé text here, or choose a TXT, PDF, or DOCX file."
          value={resumeText}
          sourceLabel={resumeSourceLabel}
          error={resumeError}
          extracting={resumeExtracting}
          reviewed={resumeReviewed}
          disabled={busy}
          onChange={onResumeTextChange}
          onFile={onResumeFile}
          onReviewedChange={onResumeReviewedChange}
        />
        <DocumentCard
          id="job-description"
          label="Job description"
          description="Text PDF, DOCX, TXT, or pasted text."
          placeholder="Paste the job description text here, or choose a TXT, PDF, or DOCX file."
          value={jobDescriptionText}
          sourceLabel={jdSourceLabel}
          error={jdError}
          extracting={jdExtracting}
          reviewed={jdReviewed}
          disabled={busy}
          onChange={onJdTextChange}
          onFile={onJdFile}
          onReviewedChange={onJdReviewedChange}
        />
      </div>

      <p className="setup-note">
        Review both previews and confirm each one.{" "}
        {resumePinned && jdPinned
          ? "Pinned copies exist for this session; editing a preview requires reviewing that text again before continuing. "
          : "Editing a preview requires reviewing that text again before continuing. "}
        If a file is scanned, encrypted, corrupt, empty, or poorly extracted, the affected file
        type is named and you can paste the text or choose a replacement without losing the other
        field.
      </p>

      {error ? (
        <p className="form-error" role="alert">
          {error}
        </p>
      ) : null}

      <div className="step-actions">
        <button
          type="button"
          className="secondary-button"
          disabled={busy || navigationDisabled}
          onClick={onBack}
        >
          Back
        </button>
        <button
          type="button"
          className="primary-button"
          disabled={!canContinue || busy || resumeExtracting || jdExtracting}
          onClick={onContinue}
        >
          {busy ? "Reviewing..." : "Review texts & continue"}
        </button>
      </div>
    </section>
  );
}
