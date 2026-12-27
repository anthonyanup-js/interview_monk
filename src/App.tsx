import { useCallback, useEffect, useRef, useState } from "react";
import type {
  MouseEvent as ReactMouseEvent,
  PointerEvent as ReactPointerEvent,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, PhysicalPosition } from "@tauri-apps/api/window";

import { ShortcutsPanel } from "./components/ShortcutsPanel";
import { Titlebar } from "./components/Titlebar";
import { maskAllSecrets } from "./components/CredentialField";
import { SessionWorkspace } from "./components/SessionWorkspace";
import { SetupFlow } from "./components/SetupFlow";
import { buildAccelerator, isReloadShortcut } from "./lib/keyboard";
import type {
  AlphaChanged,
  AppInfo,
  Platform,
  SessionSnapshot,
  ShortcutAction,
  ShortcutInfo,
  WindowModeInfo,
} from "./types";

const appWindow = getCurrentWindow();

type ResizeDirection =
  | "North"
  | "NorthEast"
  | "East"
  | "SouthEast"
  | "South"
  | "SouthWest"
  | "West"
  | "NorthWest";

const RESIZE_HANDLES: ReadonlyArray<{ direction: ResizeDirection; className: string }> = [
  { direction: "North", className: "resize-n" },
  { direction: "NorthEast", className: "resize-ne" },
  { direction: "East", className: "resize-e" },
  { direction: "SouthEast", className: "resize-se" },
  { direction: "South", className: "resize-s" },
  { direction: "SouthWest", className: "resize-sw" },
  { direction: "West", className: "resize-w" },
  { direction: "NorthWest", className: "resize-nw" },
];

interface CircleDragState {
  pointerId: number;
  startX: number;
  startY: number;
  startWindowX: number | null;
  startWindowY: number | null;
  scale: number;
  moved: boolean;
}

function App() {
  const [ready, setReady] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [productName, setProductName] = useState("");
  const [capture, setCapture] = useState<AppInfo["captureProtection"] | null>(null);
  const [alpha, setAlpha] = useState(0.96);
  const [shortcuts, setShortcuts] = useState<ShortcutInfo[]>([]);
  const [maximized, setMaximized] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const [panelOpen, setPanelOpen] = useState(false);
  const [recordingAction, setRecordingAction] = useState<ShortcutAction | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);
  const [setupFocusSignal, setSetupFocusSignal] = useState(0);
  const [sessionSnapshot, setSessionSnapshot] = useState<SessionSnapshot | null>(null);
  const [listeningActive, setListeningActive] = useState(false);
  const [listeningSessionId, setListeningSessionId] = useState<number | null>(null);

  const shortcutsButtonRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const circleButtonRef = useRef<HTMLButtonElement>(null);
  const circleDragRef = useRef<CircleDragState | null>(null);
  const suppressCircleClickRef = useRef(false);
  const shortcutsRef = useRef<ShortcutInfo[]>([]);
  const recordingRef = useRef<ShortcutAction | null>(null);
  const platformRef = useRef<Platform>("other");
  const previousCollapsedRef = useRef(false);

  const updateAlpha = useCallback((next: number) => {
    const normalized = Math.min(1, Math.max(0, Math.round(next * 100) / 100));
    document.documentElement.style.setProperty("--surface-alpha", normalized.toFixed(2));
    setAlpha(normalized);
  }, []);

  const applyShortcuts = useCallback((updated: ShortcutInfo[]) => {
    shortcutsRef.current = updated;
    setShortcuts(updated);
  }, []);

  const resumeShortcuts = useCallback(() => {
    void invoke<ShortcutInfo[]>("resume_shortcuts")
      .then((updated) => {
        applyShortcuts(updated);
      })
      .catch(() => {});
  }, [applyShortcuts]);

  const applyWindowMode = useCallback(
    (mode: WindowModeInfo) => {
      setCollapsed(mode.collapsed);
      setMaximized(mode.maximized);
      if (mode.collapsed) {
        if (recordingRef.current !== null) {
          resumeShortcuts();
        }
        recordingRef.current = null;
        setRecordingAction(null);
        setFeedback(null);
        setPanelOpen(false);
      }
    },
    [resumeShortcuts],
  );

  const applyInfo = useCallback(
    (info: AppInfo) => {
      setProductName(info.productName);
      platformRef.current = info.platform;
      setCapture(info.captureProtection);
      applyShortcuts(info.shortcuts);
      applyWindowMode(info.windowMode);
      updateAlpha(info.alpha);
      document.title = info.productName;
    },
    [applyShortcuts, applyWindowMode, updateAlpha],
  );

  useEffect(() => {
    let disposed = false;
    const cleanups: Array<() => void> = [];

    const setup = async () => {
      const info = await invoke<AppInfo>("get_app_info");
      if (disposed) {
        return;
      }
      applyInfo(info);
      const existingSession = await invoke<SessionSnapshot | null>(
        "get_session_snapshot",
      ).catch(() => null);
      if (disposed) {
        return;
      }
      if (existingSession) {
        setSessionSnapshot(existingSession);
      }
      setReady(true);

      void invoke<ShortcutInfo[]>("resume_shortcuts")
        .then((updated) => {
          if (!disposed) {
            applyShortcuts(updated);
          }
        })
        .catch(() => {});

      const unlistenAlpha = await listen<AlphaChanged>("alpha-changed", (event) => {
        if (!disposed) {
          updateAlpha(event.payload.alpha);
        }
      });
      if (disposed) {
        unlistenAlpha();
        return;
      }
      cleanups.push(unlistenAlpha);

      const unlistenShortcuts = await listen<ShortcutInfo[]>("shortcuts-changed", (event) => {
        if (disposed) {
          return;
        }
        applyShortcuts(event.payload);
      });
      if (disposed) {
        unlistenShortcuts();
        return;
      }
      cleanups.push(unlistenShortcuts);

      const unlistenScreenshot = await listen("screenshot-shortcut", () => {
        if (!disposed) window.dispatchEvent(new Event("screenshot-shortcut"));
      });
      if (disposed) {
        unlistenScreenshot();
        return;
      }
      cleanups.push(unlistenScreenshot);

      const unlistenWindowMode = await listen<WindowModeInfo>(
        "window-mode-changed",
        (event) => {
          if (!disposed) {
            applyWindowMode(event.payload);
          }
        },
      );
      if (disposed) {
        unlistenWindowMode();
        return;
      }
      cleanups.push(unlistenWindowMode);

      const unlistenResize = await appWindow.onResized(() => {
        void appWindow
          .isMaximized()
          .then((value) => {
            if (!disposed) {
              setMaximized(value);
            }
          })
          .catch(() => {});
      });
      if (disposed) {
        unlistenResize();
        return;
      }
      cleanups.push(unlistenResize);

      const maximizedNow = await appWindow.isMaximized().catch(() => false);
      if (!disposed) {
        setMaximized(maximizedNow);
      }
    };

    void setup().catch(() => {
      if (!disposed) {
        setLoadError("Could not load the application state.");
        setReady(true);
      }
    });

    return () => {
      disposed = true;
      cleanups.forEach((cleanup) => cleanup());
    };
  }, [applyInfo, applyShortcuts, applyWindowMode, updateAlpha]);

  useEffect(() => {
    let active = true;
    const sync = () => {
      void invoke<AppInfo>("get_app_info")
        .then((info) => {
          if (active) {
            applyInfo(info);
          }
        })
        .catch(() => {});
    };
    window.addEventListener("focus", sync);
    return () => {
      active = false;
      window.removeEventListener("focus", sync);
    };
  }, [applyInfo]);

  useEffect(() => {
    if (!ready) {
      return;
    }
    const timer = window.setTimeout(() => {
      if (collapsed) {
        if (document.hasFocus()) circleButtonRef.current?.focus();
      } else {
        setSetupFocusSignal((value) => value + 1);
      }
    }, 0);
    return () => window.clearTimeout(timer);
  }, [ready, collapsed]);

  useEffect(() => {
    if (collapsed) {
      maskAllSecrets();
      if (document.hasFocus()) circleButtonRef.current?.focus();
    } else if (previousCollapsedRef.current) {
      setSetupFocusSignal((value) => value + 1);
    }
    previousCollapsedRef.current = collapsed;
  }, [collapsed]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      const recording = recordingRef.current;
      if (isReloadShortcut(event)) {
        if (recording) {
          setFeedback("That shortcut is reserved for reload protection.");
        }
        return;
      }

      if (recording) {
        if (event.key === "Escape") {
          event.preventDefault();
          recordingRef.current = null;
          setRecordingAction(null);
          setFeedback(null);
          resumeShortcuts();
          return;
        }
        if (event.repeat) {
          return;
        }
        const accelerator = buildAccelerator(event, platformRef.current);
        if (accelerator === null) {
          return;
        }
        event.preventDefault();
        event.stopPropagation();
        if (accelerator === "") {
          setFeedback("Include Ctrl, Alt, Shift, or Cmd.");
          return;
        }
        const action = recording;
        recordingRef.current = null;
        setRecordingAction(null);
        void (async () => {
          let message: string | null = null;
          try {
            await invoke<ShortcutInfo[]>("rebind_shortcut", { action, accelerator });
          } catch (error: unknown) {
            message = typeof error === "string" ? error : "That shortcut could not be saved.";
          }
          try {
            const updated = await invoke<ShortcutInfo[]>("resume_shortcuts");
            applyShortcuts(updated);
            const item = updated.find((entry) => entry.action === action);
            if (message) {
              setFeedback(message);
            } else if (item && !item.globalRegistered) {
              setFeedback("Saved for in-app use; global shortcut unavailable.");
            } else {
              setFeedback(null);
            }
          } catch {
            setFeedback(message ?? "Shortcut could not be applied.");
          }
        })();
        return;
      }

      if (event.repeat) {
        return;
      }

      const binding = shortcutsRef.current.find(
        (item) =>
          !item.globalRegistered &&
          item.keyCode === event.code &&
          item.ctrl === event.ctrlKey &&
          item.meta === event.metaKey &&
          item.alt === event.altKey &&
          item.shift === event.shiftKey,
      );
      if (!binding) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      if (binding.action === "take_screenshot") {
        if (!event.repeat) window.dispatchEvent(new Event("screenshot-shortcut"));
      } else if (binding.action === "toggle_collapsed") {
        void invoke<WindowModeInfo>("toggle_window_collapsed")
          .then((mode) => {
            applyWindowMode(mode);
          })
          .catch(() => {});
      } else {
        void invoke<number>("adjust_alpha", { action: binding.action })
          .then((nextAlpha) => {
            updateAlpha(nextAlpha);
          })
          .catch(() => {});
      }
    };

    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [applyShortcuts, applyWindowMode, resumeShortcuts, updateAlpha]);

  useEffect(() => {
    const handleBlur = () => {
      if (recordingRef.current === null) {
        return;
      }
      recordingRef.current = null;
      setRecordingAction(null);
      setFeedback(null);
      resumeShortcuts();
    };
    window.addEventListener("blur", handleBlur);
    return () => window.removeEventListener("blur", handleBlur);
  }, [resumeShortcuts]);

  const closePanel = useCallback(
    (restoreFocus: boolean) => {
      if (recordingRef.current !== null) {
        resumeShortcuts();
      }
      recordingRef.current = null;
      setRecordingAction(null);
      setFeedback(null);
      setPanelOpen(false);
      if (restoreFocus) {
        if (document.hasFocus()) shortcutsButtonRef.current?.focus();
      }
    },
    [resumeShortcuts],
  );

  useEffect(() => {
    if (!panelOpen || recordingAction) {
      return;
    }
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") {
        return;
      }
      event.preventDefault();
      closePanel(true);
    };
    window.addEventListener("keydown", handleKeyDown, true);
    return () => window.removeEventListener("keydown", handleKeyDown, true);
  }, [panelOpen, recordingAction, closePanel]);

  useEffect(() => {
    if (!panelOpen) {
      return;
    }
    const handlePointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) {
        return;
      }
      if (panelRef.current?.contains(target)) {
        return;
      }
      if (shortcutsButtonRef.current?.contains(target)) {
        return;
      }
      if (recordingRef.current !== null) {
        resumeShortcuts();
      }
      recordingRef.current = null;
      setRecordingAction(null);
      setFeedback(null);
      setPanelOpen(false);
    };
    document.addEventListener("pointerdown", handlePointerDown, true);
    return () => document.removeEventListener("pointerdown", handlePointerDown, true);
  }, [panelOpen, resumeShortcuts]);

  const handleToggleShortcuts = useCallback(() => {
    if (panelOpen) {
      closePanel(true);
    } else {
      setFeedback(null);
      setPanelOpen(true);
    }
  }, [panelOpen, closePanel]);

  const handleStartRecording = useCallback((action: ShortcutAction) => {
    setFeedback(null);
    const alreadyRecording = recordingRef.current !== null;
    recordingRef.current = action;
    setRecordingAction(action);
    if (!alreadyRecording) {
      void invoke<ShortcutInfo[]>("suspend_shortcuts").catch(() => {
        recordingRef.current = null;
        setRecordingAction(null);
        setFeedback("Shortcut capture could not start.");
      });
    }
  }, []);

  const handleCancelRecording = useCallback(() => {
    recordingRef.current = null;
    setRecordingAction(null);
    setFeedback(null);
    resumeShortcuts();
  }, [resumeShortcuts]);

  const handleResetShortcuts = useCallback(() => {
    recordingRef.current = null;
    setRecordingAction(null);
    void invoke<ShortcutInfo[]>("reset_shortcuts")
      .then((updated) => {
        applyShortcuts(updated);
        setFeedback(null);
      })
      .catch(() => {
        setFeedback("Shortcuts could not be reset.");
      });
  }, [applyShortcuts]);

  const handleMinimize = useCallback(() => {
    void invoke<WindowModeInfo>("set_window_collapsed", { collapsed: true })
      .then((mode) => {
        applyWindowMode(mode);
      })
      .catch(() => {});
  }, [applyWindowMode]);

  const handleToggleMaximize = useCallback(() => {
    void appWindow
      .toggleMaximize()
      .then(() => appWindow.isMaximized())
      .then((value) => setMaximized(value))
      .catch(() => {});
  }, []);

  const handleQuit = useCallback(() => {
    void invoke("quit_app").catch(() => {});
  }, []);

  const handleSessionStarted = useCallback((snapshot: SessionSnapshot) => {
    setSessionSnapshot(snapshot);
    setListeningActive(false);
    setListeningSessionId(snapshot.sessionId);
    setPanelOpen(false);
    setFeedback(null);
  }, []);

  const handleSessionEnded = useCallback(() => {
    setSessionSnapshot(null);
    setListeningActive(false);
    setListeningSessionId(null);
    setPanelOpen(false);
    setFeedback(null);
    setSetupFocusSignal((value) => value + 1);
  }, []);

  const handleListeningActivityChange = useCallback(
    (sessionId: number, active: boolean) => {
      setListeningSessionId(sessionId);
      setListeningActive(active);
    },
    [],
  );

  const handleCollapsedStopListening = useCallback(() => {
    if (listeningSessionId === null) {
      return;
    }
    void invoke("stop_listening", { sessionId: listeningSessionId }).catch(() => {});
  }, [listeningSessionId]);

  const handleTitlebarMouseDown = useCallback(
    (event: ReactMouseEvent<HTMLElement>) => {
      if (event.button !== 0) {
        return;
      }
      const target = event.target;
      if (!(target instanceof Element) || target.closest("button, input, a")) {
        return;
      }
      if (event.detail === 2) {
        handleToggleMaximize();
        return;
      }
      void appWindow.startDragging().catch(() => {});
    },
    [handleToggleMaximize],
  );

  const handleResizeMouseDown = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>, direction: ResizeDirection) => {
      if (event.button !== 0) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      void appWindow.startResizeDragging(direction).catch(() => {});
    },
    [],
  );

  const handleCirclePointerDown = useCallback(
    (event: ReactPointerEvent<HTMLButtonElement>) => {
      if (event.button !== 0) {
        return;
      }
      suppressCircleClickRef.current = false;
      circleDragRef.current = {
        pointerId: event.pointerId,
        startX: event.screenX,
        startY: event.screenY,
        startWindowX: null,
        startWindowY: null,
        scale: window.devicePixelRatio || 1,
        moved: false,
      };
      try {
        event.currentTarget.setPointerCapture(event.pointerId);
      } catch {
        // Pointer capture can fail if the pointer is already inactive.
      }
      void appWindow
        .outerPosition()
        .then((position) => {
          const drag = circleDragRef.current;
          if (drag && drag.pointerId === event.pointerId) {
            drag.startWindowX = position.x;
            drag.startWindowY = position.y;
          }
        })
        .catch(() => {});
    },
    [],
  );

  const handleCirclePointerMove = useCallback(
    (event: ReactPointerEvent<HTMLButtonElement>) => {
      const drag = circleDragRef.current;
      if (!drag || drag.pointerId !== event.pointerId) {
        return;
      }
      const dx = event.screenX - drag.startX;
      const dy = event.screenY - drag.startY;
      if (!drag.moved && Math.hypot(dx, dy) >= 4) {
        drag.moved = true;
        suppressCircleClickRef.current = true;
      }
      if (!drag.moved || drag.startWindowX === null || drag.startWindowY === null) {
        return;
      }
      const nextX = Math.round(drag.startWindowX + dx * drag.scale);
      const nextY = Math.round(drag.startWindowY + dy * drag.scale);
      void appWindow.setPosition(new PhysicalPosition(nextX, nextY)).catch(() => {});
    },
    [],
  );

  const handleCirclePointerEnd = useCallback(
    (event: ReactPointerEvent<HTMLButtonElement>) => {
      const drag = circleDragRef.current;
      if (drag && drag.pointerId === event.pointerId) {
        try {
          event.currentTarget.releasePointerCapture(event.pointerId);
        } catch {
          // Pointer capture may already be released.
        }
        circleDragRef.current = null;
      }
    },
    [],
  );

  const handleCircleClick = useCallback(() => {
    if (suppressCircleClickRef.current) {
      suppressCircleClickRef.current = false;
      return;
    }
    void invoke<WindowModeInfo>("set_window_collapsed", { collapsed: false })
      .then((mode) => {
        applyWindowMode(mode);
      })
      .catch(() => {});
  }, [applyWindowMode]);

  const displayName = productName || "Interview Monk";

  const initials =
    displayName
      .split(/\s+/)
      .filter((part) => part.length > 0)
      .map((part) => part.charAt(0))
      .join("")
      .slice(0, 2)
      .toUpperCase() || "IM";

  return (
    <>
      <div
        className={`app-shell${maximized ? " is-maximized" : ""}${collapsed ? " is-hidden" : ""}`}
        aria-hidden={collapsed ? true : undefined}
      >
        <Titlebar
          productName={displayName}
          panelOpen={panelOpen}
          maximized={maximized}
          shortcutsButtonRef={shortcutsButtonRef}
          onTitlebarMouseDown={handleTitlebarMouseDown}
          onToggleShortcuts={handleToggleShortcuts}
          onMinimize={handleMinimize}
          onToggleMaximize={handleToggleMaximize}
          onQuit={handleQuit}
        />
        <main
          className={
            sessionSnapshot ? "workspace session-workspace" : "workspace setup-workspace"
          }
        >
          {sessionSnapshot ? (
            <SessionWorkspace
              initialSnapshot={sessionSnapshot}
              shortcutsPanelOpen={panelOpen}
              screenshotShortcut={shortcuts.find(item => item.action === "take_screenshot")?.display}
              focusSignal={setupFocusSignal}
              onSessionEnded={handleSessionEnded}
              onListeningActivityChange={handleListeningActivityChange}
            />
          ) : (
            <SetupFlow
              focusSignal={setupFocusSignal}
              onSessionStarted={handleSessionStarted}
            />
          )}
        </main>
        <footer className="statusbar">
          {loadError ? (
            <div className="capture-status" role="alert">
              <span className="capture-message">{loadError}</span>
            </div>
          ) : (
            <div className="capture-status" role="status">
              <span className="capture-message">
                {capture ? capture.message : "Capture protection unavailable"}
              </span>
              {capture?.detail ? <span className="capture-detail">{capture.detail}</span> : null}
            </div>
          )}
          <div
            className="alpha-readout"
            aria-label={`Surface opacity ${Math.round(alpha * 100)} percent`}
          >
            {Math.round(alpha * 100)}%
          </div>
        </footer>
        {panelOpen ? (
          <ShortcutsPanel
            shortcuts={shortcuts}
            recordingAction={recordingAction}
            feedback={feedback}
            panelRef={panelRef}
            onStartRecording={handleStartRecording}
            onCancelRecording={handleCancelRecording}
            onReset={handleResetShortcuts}
            onClose={() => closePanel(true)}
          />
        ) : null}
        {!maximized
          ? RESIZE_HANDLES.map((handle) => (
              <div
                key={handle.direction}
                className={`resize-handle ${handle.className}`}
                aria-hidden="true"
                onMouseDown={(event) => handleResizeMouseDown(event, handle.direction)}
              />
            ))
          : null}
      </div>
      {collapsed ? (
        <div className="app-shell is-collapsed">
          <button
            ref={circleButtonRef}
            type="button"
            className={`collapsed-circle${listeningActive ? " is-listening" : ""}`}
            aria-label="Restore window"
            title="Drag to move, click or press shortcut to restore"
            onPointerDown={handleCirclePointerDown}
            onPointerMove={handleCirclePointerMove}
            onPointerUp={handleCirclePointerEnd}
            onPointerCancel={handleCirclePointerEnd}
            onClick={handleCircleClick}
          >
            <span className="collapsed-circle-mark" aria-hidden="true">
              {initials}
            </span>
          </button>
          {listeningActive ? (
            <button
              type="button"
              className="collapsed-stop-button"
              aria-label="Stop listening"
              title="Stop listening"
              onPointerDown={(event) => event.stopPropagation()}
              onClick={(event) => {
                event.stopPropagation();
                handleCollapsedStopListening();
              }}
            >
              Stop
            </button>
          ) : null}
        </div>
      ) : null}
    </>
  );
}

export default App;
