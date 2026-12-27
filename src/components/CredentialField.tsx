import { forwardRef, useCallback, useEffect, useImperativeHandle, useRef, useState } from "react";
import type { FocusEvent as ReactFocusEvent, MouseEvent as ReactMouseEvent } from "react";

const REVEAL_DURATION_MS = 15_000;
export const MASK_SECRETS_EVENT = "interview-monk-mask-secrets";

export function maskAllSecrets() {
  window.dispatchEvent(new Event(MASK_SECRETS_EVENT));
}

export interface CredentialFieldHandle {
  flush: () => Promise<boolean>;
  clear: () => void;
  focus: () => void;
}

interface CredentialFieldProps {
  label: string;
  saved: boolean;
  initialEditing?: boolean;
  onSave: (secret: string) => Promise<void>;
  onRemove: () => Promise<void>;
  onReveal: () => Promise<string>;
  onBusyChange?: (busy: boolean) => void;
}

function errorMessage(error: unknown, fallback: string): string {
  return typeof error === "string" && error.trim().length > 0 ? error : fallback;
}

export const CredentialField = forwardRef<CredentialFieldHandle, CredentialFieldProps>(
  function CredentialField(
    { label, saved, initialEditing = false, onSave, onRemove, onReveal, onBusyChange },
    ref,
  ) {
    const [value, setValue] = useState("");
    const [editing, setEditing] = useState(!saved || initialEditing);
    const [revealed, setRevealed] = useState(false);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const inputRef = useRef<HTMLInputElement>(null);
    const timerRef = useRef<number | null>(null);
    const revealAttemptRef = useRef(0);
    const mountedRef = useRef(true);
    const savedRef = useRef(saved);
    const busyRef = useRef(false);
    const onBusyChangeRef = useRef(onBusyChange);
    savedRef.current = saved;
    onBusyChangeRef.current = onBusyChange;

    const setBusyState = useCallback((next: boolean) => {
      busyRef.current = next;
      setBusy(next);
      onBusyChangeRef.current?.(next);
    }, []);

    const clearTimer = useCallback(() => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    }, []);

    const clearAllTemporary = useCallback(() => {
      clearTimer();
      revealAttemptRef.current += 1;
      setValue("");
      setRevealed(false);
      setEditing(!savedRef.current);
      setError(null);
    }, [clearTimer]);

    const hideRevealed = useCallback(() => {
      clearTimer();
      revealAttemptRef.current += 1;
      setValue("");
      setRevealed(false);
      setEditing(!savedRef.current);
      setError(null);
    }, [clearTimer]);

    useEffect(() => {
      if (!saved) {
        setEditing(true);
        setRevealed(false);
      }
    }, [saved]);

    useEffect(() => {
      mountedRef.current = true;
      return () => {
        mountedRef.current = false;
        revealAttemptRef.current += 1;
        clearTimer();
      };
    }, [clearTimer]);

    useEffect(() => {
      const clearAll = () => clearAllTemporary();
      const handleVisibility = () => {
        if (document.visibilityState === "hidden") {
          clearAllTemporary();
        }
      };
      const handleMaskEvent = () => clearAllTemporary();
      window.addEventListener("blur", clearAll);
      window.addEventListener(MASK_SECRETS_EVENT, handleMaskEvent);
      document.addEventListener("visibilitychange", handleVisibility);
      return () => {
        window.removeEventListener("blur", clearAll);
        window.removeEventListener(MASK_SECRETS_EVENT, handleMaskEvent);
        document.removeEventListener("visibilitychange", handleVisibility);
      };
    }, [clearAllTemporary]);

    const saveCurrent = useCallback(async (): Promise<boolean> => {
      if (busyRef.current) {
        return false;
      }
      if (value.trim().length === 0) {
        if (saved) {
          clearTimer();
          revealAttemptRef.current += 1;
          setValue("");
          setRevealed(false);
          setEditing(false);
          setError(null);
          return true;
        }
        setError("Enter a key.");
        return false;
      }
      setBusyState(true);
      setError(null);
      try {
        await onSave(value);
        if (mountedRef.current) {
          clearTimer();
          revealAttemptRef.current += 1;
          setValue("");
          setRevealed(false);
          setEditing(false);
        }
        return true;
      } catch (saveError) {
        if (mountedRef.current) {
          setError(errorMessage(saveError, "The key could not be saved."));
        }
        return false;
      } finally {
        if (mountedRef.current) {
          setBusyState(false);
        }
      }
    }, [clearTimer, onSave, saved, setBusyState, value]);

    useImperativeHandle(
      ref,
      () => ({
        flush: async () => {
          if (saved && !editing && !revealed) {
            return true;
          }
          return saveCurrent();
        },
        clear: () => clearAllTemporary(),
        focus: () => document.hasFocus() && inputRef.current?.focus(),
      }),
      [clearAllTemporary, editing, revealed, saveCurrent, saved],
    );

    const handleReveal = async () => {
      if (busyRef.current) {
        return;
      }
      const attempt = revealAttemptRef.current + 1;
      revealAttemptRef.current = attempt;
      setBusyState(true);
      setError(null);
      try {
        const secret = await onReveal();
        if (
          !mountedRef.current ||
          attempt !== revealAttemptRef.current ||
          !document.hasFocus() ||
          document.visibilityState === "hidden"
        ) {
          return;
        }
        setValue(secret);
        setRevealed(true);
        setEditing(true);
        clearTimer();
        timerRef.current = window.setTimeout(() => {
          hideRevealed();
        }, REVEAL_DURATION_MS);
      } catch (revealError) {
        if (mountedRef.current && attempt === revealAttemptRef.current) {
          setError(errorMessage(revealError, "The saved key could not be revealed."));
        }
      } finally {
        if (mountedRef.current) {
          setBusyState(false);
        }
      }
    };

    const handleRemove = async () => {
      if (busyRef.current) {
        return;
      }
      setBusyState(true);
      setError(null);
      try {
        await onRemove();
        if (mountedRef.current) {
          clearTimer();
          revealAttemptRef.current += 1;
          setValue("");
          setRevealed(false);
          setEditing(true);
          setError(null);
        }
      } catch (removeError) {
        if (mountedRef.current) {
          setError(errorMessage(removeError, "The saved key could not be removed."));
        }
      } finally {
        if (mountedRef.current) {
          setBusyState(false);
        }
      }
    };

    const handleEdit = () => {
      if (busyRef.current) {
        return;
      }
      clearTimer();
      revealAttemptRef.current += 1;
      setValue("");
      setRevealed(false);
      setEditing(true);
      setError(null);
      window.setTimeout(() => document.hasFocus() && inputRef.current?.focus(), 0);
    };

    const handleContainerBlur = (event: ReactFocusEvent<HTMLDivElement>) => {
      const next = event.relatedTarget;
      if (next instanceof Node && event.currentTarget.contains(next)) {
        return;
      }
      revealAttemptRef.current += 1;
      if (revealed) {
        hideRevealed();
      }
    };

    const keepFocus = (event: ReactMouseEvent<HTMLButtonElement>) => {
      event.preventDefault();
    };

    const showInput = editing || revealed;
    const placeholder =
      saved && !editing && !revealed
        ? "Saved key is hidden"
        : saved && editing
          ? "Enter a new key (blank keeps saved)"
          : "Enter key";

    return (
      <div className="credential-field" onBlur={handleContainerBlur}>
        <div className="credential-header">
          <span className="field-label">{label}</span>
          <span className={`credential-status${saved ? " is-saved" : ""}`}>
            {saved ? "Saved in OS credential vault" : "No key saved"}
          </span>
        </div>
        <div className="credential-input-row">
          <input
            ref={inputRef}
            className="text-input credential-input"
            type={revealed ? "text" : "password"}
            value={value}
            onChange={(event) => setValue(event.currentTarget.value)}
            readOnly={saved && !editing && !revealed}
            disabled={busy}
            placeholder={placeholder}
            autoComplete="off"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            autoFocus={document.hasFocus() && (!saved || initialEditing)}
            aria-label={label}
          />
          <div className="credential-actions">
            {saved && !revealed ? (
              <button
                type="button"
                className="text-button"
                onMouseDown={keepFocus}
                disabled={busy}
                onClick={() => {
                  void handleReveal();
                }}
              >
                Reveal
              </button>
            ) : null}
            {revealed ? (
              <button
                type="button"
                className="text-button"
                onMouseDown={keepFocus}
                disabled={busy}
                onClick={hideRevealed}
              >
                Hide
              </button>
            ) : null}
            {saved && !editing && !revealed ? (
              <button
                type="button"
                className="text-button"
                onMouseDown={keepFocus}
                disabled={busy}
                onClick={handleEdit}
              >
                Edit
              </button>
            ) : null}
            {showInput || !saved ? (
              <button
                type="button"
                className="text-button primary-button-small"
                onMouseDown={keepFocus}
                disabled={busy}
                onClick={() => {
                  void saveCurrent();
                }}
              >
                Save
              </button>
            ) : null}
            {saved ? (
              <button
                type="button"
                className="text-button"
                onMouseDown={keepFocus}
                disabled={busy}
                onClick={() => {
                  void handleRemove();
                }}
              >
                Remove
              </button>
            ) : null}
          </div>
        </div>
        {saved && editing && !revealed ? (
          <p className="credential-hint">Leave the field blank to keep the saved key.</p>
        ) : null}
        {revealed ? (
          <p className="credential-warning" role="status">
            Revealed keys may be shared. The field hides after 15 seconds, on blur, navigation, or
            lock.
          </p>
        ) : null}
        {error ? (
          <p className="form-error" role="alert">
            {error}
          </p>
        ) : null}
      </div>
    );
  },
);
