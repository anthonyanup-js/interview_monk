import type { FormEvent, RefObject } from "react";

interface WelcomeProps {
  username: string;
  onUsernameChange: (value: string) => void;
  inputRef: RefObject<HTMLInputElement | null>;
  onSubmit: () => void;
  submitting: boolean;
  error: string | null;
}

export function Welcome({
  username,
  onUsernameChange,
  inputRef,
  onSubmit,
  submitting,
  error,
}: WelcomeProps) {
  const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    onSubmit();
  };

  return (
    <section className="setup-step welcome" aria-labelledby="welcome-title">
      <h1 id="welcome-title">Welcome</h1>
      <p className="welcome-copy">Enter a username.</p>
      <form className="setup-form" onSubmit={handleSubmit} noValidate>
        <label className="field-label" htmlFor="username">
          Username
        </label>
        <input
          ref={inputRef}
          id="username"
          className="text-input"
          type="text"
          value={username}
          onChange={(event) => onUsernameChange(event.currentTarget.value)}
          placeholder="Username"
          autoComplete="off"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          autoFocus={document.hasFocus()}
          disabled={submitting}
          aria-invalid={error ? true : undefined}
        />
        {error ? (
          <p className="form-error" role="alert">
            {error}
          </p>
        ) : null}
        <div className="step-actions">
          <button type="submit" className="primary-button" disabled={submitting}>
            {submitting ? "Checking..." : "Continue"}
          </button>
        </div>
      </form>
      <p className="setup-note">
        Profiles stay on this computer. Anyone using this unlocked OS login can reveal saved keys.
      </p>
    </section>
  );
}
