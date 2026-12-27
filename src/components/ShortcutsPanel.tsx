import { useEffect, useRef } from "react";
import type { RefObject } from "react";

import type { ShortcutAction, ShortcutInfo } from "../types";

interface ShortcutsPanelProps {
  shortcuts: ShortcutInfo[];
  recordingAction: ShortcutAction | null;
  feedback: string | null;
  panelRef: RefObject<HTMLDivElement | null>;
  onStartRecording: (action: ShortcutAction) => void;
  onCancelRecording: () => void;
  onReset: () => void;
  onClose: () => void;
}

function PanelCloseIcon() {
  return (
    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" focusable="false">
      <path
        d="M4 4l8 8M12 4l-8 8"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function ShortcutsPanel({
  shortcuts,
  recordingAction,
  feedback,
  panelRef,
  onStartRecording,
  onCancelRecording,
  onReset,
  onClose,
}: ShortcutsPanelProps) {
  const closeButtonRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (document.hasFocus()) closeButtonRef.current?.focus();
  }, []);

  return (
    <div
      ref={panelRef}
      id="shortcuts-panel"
      className="shortcuts-panel"
      role="dialog"
      aria-modal="false"
      aria-labelledby="shortcuts-title"
    >
      <div className="shortcuts-header">
        <h2 id="shortcuts-title">Shortcuts</h2>
        <button
          ref={closeButtonRef}
          type="button"
          className="icon-button"
          aria-label="Close shortcuts"
          title="Close"
          onClick={onClose}
        >
          <PanelCloseIcon />
        </button>
      </div>
      <p className="shortcuts-hint">
        Global shortcuts work when another app is focused. In-app shortcuts work in this window.
        Changes last for this session only.
      </p>
      <ul className="shortcut-list">
        {shortcuts.map((item) => {
          const isRecording = recordingAction === item.action;
          const status = item.globalRegistered
            ? "Global shortcut active"
            : `${item.error ?? "Global shortcut unavailable."} In-app shortcut still works.`;

          return (
            <li className="shortcut-row" key={item.action}>
              <div className="shortcut-meta">
                <span className="shortcut-label">{item.label}</span>
                <span
                  className={`shortcut-status${item.globalRegistered ? "" : " shortcut-status-warning"}`}
                >
                  {status}
                </span>
              </div>
              <div className="shortcut-controls">
                <kbd className="shortcut-keys" aria-live="polite">
                  {isRecording ? "Press keys..." : item.display}
                </kbd>
                <button
                  type="button"
                  className="text-button"
                  data-keyboard-input
                  aria-label={
                    isRecording ? `Cancel changing ${item.label}` : `Change ${item.label} shortcut`
                  }
                  onClick={() => {
                    if (isRecording) {
                      onCancelRecording();
                    } else {
                      onStartRecording(item.action);
                    }
                  }}
                >
                  {isRecording ? "Cancel" : "Change"}
                </button>
              </div>
            </li>
          );
        })}
      </ul>
      {recordingAction ? (
        <p className="shortcuts-recording" role="status">
          Press a shortcut with Ctrl, Alt, Shift, or Cmd. Esc cancels.
        </p>
      ) : null}
      {feedback ? (
        <p className="shortcuts-feedback" role="status">
          {feedback}
        </p>
      ) : null}
      <div className="shortcuts-footer">
        <button type="button" className="text-button" onClick={onReset}>
          Restore defaults
        </button>
      </div>
    </div>
  );
}
