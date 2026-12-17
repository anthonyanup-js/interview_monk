import type { MouseEvent, RefObject } from "react";

interface TitlebarProps {
  productName: string;
  panelOpen: boolean;
  alwaysOnTop: boolean;
  maximized: boolean;
  shortcutsButtonRef: RefObject<HTMLButtonElement | null>;
  onTitlebarMouseDown: (event: MouseEvent<HTMLElement>) => void;
  onToggleShortcuts: () => void;
  onToggleAlwaysOnTop: () => void;
  onMinimize: () => void;
  onToggleMaximize: () => void;
  onQuit: () => void;
}

function MinimizeIcon() {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false">
      <path d="M3 8h10" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
    </svg>
  );
}

function MaximizeIcon() {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false">
      <rect
        x="3"
        y="3"
        width="10"
        height="10"
        rx="1"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
      />
    </svg>
  );
}

function RestoreIcon() {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false">
      <rect
        x="5.5"
        y="3"
        width="7.5"
        height="7.5"
        rx="1"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
      />
      <path
        d="M3 6.5v5.5a1 1 0 0 0 1 1h6"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

function PinIcon() {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false">
      <path
        d="M9.5 2.5l4 4-1.1.4-2.2 2.2.4 2.3-1.2 1.2-2.9-2.9-3.8 3.8 3.8-3.8-2.9-2.9 1.2-1.2 2.3.4 2.2-2.2z"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.2"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function CloseIcon() {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false">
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

export function Titlebar({
  productName,
  panelOpen,
  alwaysOnTop,
  maximized,
  shortcutsButtonRef,
  onTitlebarMouseDown,
  onToggleShortcuts,
  onToggleAlwaysOnTop,
  onMinimize,
  onToggleMaximize,
  onQuit,
}: TitlebarProps) {
  return (
    <header className="titlebar" onMouseDown={onTitlebarMouseDown}>
      <span className="product-name" title={productName}>
        {productName}
      </span>
      <div className="titlebar-controls">
        <button
          ref={shortcutsButtonRef}
          type="button"
          className="text-button titlebar-text-button"
          aria-expanded={panelOpen}
          aria-controls="shortcuts-panel"
          aria-label="Shortcuts"
          title="Keyboard shortcuts"
          onClick={onToggleShortcuts}
        >
          Shortcuts
        </button>
        <button
          type="button"
          className={`icon-button${alwaysOnTop ? " is-active" : ""}`}
          aria-label="Always on top"
          aria-pressed={alwaysOnTop}
          title={alwaysOnTop ? "Disable always on top" : "Always on top"}
          onClick={onToggleAlwaysOnTop}
        >
          <PinIcon />
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Minimize window"
          title="Minimize"
          onClick={onMinimize}
        >
          <MinimizeIcon />
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label={maximized ? "Restore window" : "Maximize window"}
          title={maximized ? "Restore" : "Maximize"}
          onClick={onToggleMaximize}
        >
          {maximized ? <RestoreIcon /> : <MaximizeIcon />}
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Quit"
          title="Quit"
          onClick={onQuit}
        >
          <CloseIcon />
        </button>
      </div>
    </header>
  );
}
