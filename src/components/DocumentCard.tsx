import { useRef } from "react";

interface DocumentCardProps {
  id: string;
  label: string;
  description: string;
  placeholder: string;
  value: string;
  sourceLabel: string | null;
  error: string | null;
  extracting: boolean;
  reviewed: boolean;
  disabled?: boolean;
  onChange: (value: string) => void;
  onFile: (file: File) => void;
  onReviewedChange: (reviewed: boolean) => void;
}

const FILE_ACCEPT =
  ".txt,.pdf,.docx,text/plain,application/pdf,application/vnd.openxmlformats-officedocument.wordprocessingml.document";

export function DocumentCard({
  id,
  label,
  description,
  placeholder,
  value,
  sourceLabel,
  error,
  extracting,
  reviewed,
  disabled = false,
  onChange,
  onFile,
  onReviewedChange,
}: DocumentCardProps) {
  const inputRef = useRef<HTMLInputElement>(null);
  const trimmedLength = value.trim().length;
  const headline = sourceLabel ?? (trimmedLength > 0 ? "Pasted or edited text" : "No text yet");

  return (
    <div className="document-card">
      <div className="document-card-header">
        <div>
          <h2>{label}</h2>
          <p className="document-description">{description}</p>
        </div>
        <button
          type="button"
          className="text-button"
          disabled={extracting || disabled}
          onClick={() => inputRef.current?.click()}
        >
          {extracting ? "Extracting..." : "Choose file"}
        </button>
        <input
          ref={inputRef}
          className="visually-hidden"
          type="file"
          accept={FILE_ACCEPT}
          disabled={extracting || disabled}
          onChange={(event) => {
            const input = event.currentTarget;
            const file = input.files?.[0];
            input.value = "";
            if (file) {
              onFile(file);
            }
          }}
          aria-label={`Choose a ${label} file (TXT, PDF, or DOCX)`}
        />
      </div>

      <p className="document-meta" role="status">
        {headline}
        {trimmedLength > 0 ? ` · ${value.length.toLocaleString()} characters` : ""}
      </p>

      <textarea
        id={`${id}-text`}
        className="text-input document-textarea"
        value={value}
        onChange={(event) => onChange(event.currentTarget.value)}
        placeholder={placeholder}
        disabled={extracting || disabled}
        readOnly={disabled}
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        aria-label={label}
      />

      <label className="review-check">
        <input
          type="checkbox"
          checked={reviewed}
          disabled={extracting || disabled || trimmedLength === 0}
          onChange={(event) => onReviewedChange(event.currentTarget.checked)}
        />
        <span>I reviewed this {label.toLowerCase()} text</span>
      </label>

      {error ? (
        <p className="form-error document-error" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}
