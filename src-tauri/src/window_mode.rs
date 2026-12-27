use serde::Serialize;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager};

use crate::state::AppState;

const COLLAPSED_SIZE: f64 = 64.0;
const COLLAPSED_MARGIN: f64 = 12.0;
const NORMAL_MIN_WIDTH: f64 = 520.0;
const NORMAL_MIN_HEIGHT: f64 = 420.0;
const DEFAULT_WIDTH: f64 = 760.0;
const DEFAULT_HEIGHT: f64 = 620.0;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowModeInfo {
    pub collapsed: bool,
    pub always_on_top: bool,
    pub maximized: bool,
}

#[cfg(target_os = "windows")]
pub fn install_mouse_activation(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{MA_NOACTIVATE, WM_MOUSEACTIVATE, WM_NCDESTROY};

    unsafe extern "system" fn on_message(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        _: usize,
    ) -> LRESULT {
        // Deliver the click without automatic activation. Editors explicitly
        // request keyboard focus from pointer.ts once the target is known.
        if message == WM_MOUSEACTIVATE {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        unsafe {
            if message == WM_NCDESTROY {
                let _ = RemoveWindowSubclass(hwnd, Some(on_message), id);
            }
            DefSubclassProc(hwnd, message, wparam, lparam)
        }
    }

    // Called on the window thread during setup. No borrowed callback data.
    if !unsafe { SetWindowSubclass(window.hwnd()?, Some(on_message), 1, 0) }.as_bool() {
        eprintln!("Mouse activation filter unavailable, using normal Windows focus");
    }
    Ok(())
}

pub fn ensure_visible(window: &tauri::WebviewWindow) {
    let minimized = window.is_minimized().unwrap_or(false);
    if !minimized && window.is_visible().unwrap_or(false) {
        return;
    }
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = window.hwnd() {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindowAsync, SW_SHOWNOACTIVATE};
        // The standard restore operation also activates the window.
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
        }
        return;
    }
    if minimized {
        let _ = window.unminimize();
    }
    let _ = window.show();
}

pub fn current_info(app: &AppHandle, state: &AppState) -> WindowModeInfo {
    let collapsed = state
        .window_mode
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .collapsed;
    let (always_on_top, maximized) = app
        .get_webview_window("main")
        .map(|window| {
            (
                window.is_always_on_top().unwrap_or(false),
                window.is_maximized().unwrap_or(false),
            )
        })
        .unwrap_or((false, false));
    WindowModeInfo {
        collapsed,
        always_on_top,
        maximized,
    }
}

pub fn toggle_collapsed(app: &AppHandle, state: &AppState) -> WindowModeInfo {
    let collapsed = state
        .window_mode
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .collapsed;
    set_collapsed(app, state, !collapsed)
}

pub fn set_collapsed(app: &AppHandle, state: &AppState, collapsed: bool) -> WindowModeInfo {
    let window = match app.get_webview_window("main") {
        Some(window) => window,
        None => return current_info(app, state),
    };

    let already_collapsed = state
        .window_mode
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .collapsed;
    if already_collapsed == collapsed {
        return current_info(app, state);
    }

    if collapsed {
        ensure_visible(&window);
        let saved_maximized = window.is_maximized().unwrap_or(false);
        if saved_maximized {
            let _ = window.unmaximize();
        }
        let saved_size = window.inner_size().ok();
        let saved_position = window.outer_position().ok();

        {
            let mut mode = state
                .window_mode
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            mode.collapsed = true;
            mode.saved_size = saved_size;
            mode.saved_position = saved_position;
            mode.saved_maximized = saved_maximized;
        }

        let _ = window.set_min_size(Some(LogicalSize::new(COLLAPSED_SIZE, COLLAPSED_SIZE)));
        let _ = window.set_size(LogicalSize::new(COLLAPSED_SIZE, COLLAPSED_SIZE));

        let (x, y) = window
            .current_monitor()
            .ok()
            .flatten()
            .map(|monitor| {
                let scale = monitor.scale_factor();
                let scale = if scale > 0.0 { scale } else { 1.0 };
                let position = monitor.position();
                (
                    position.x as f64 / scale + COLLAPSED_MARGIN,
                    position.y as f64 / scale + COLLAPSED_MARGIN,
                )
            })
            .unwrap_or((COLLAPSED_MARGIN, COLLAPSED_MARGIN));
        let _ = window.set_position(LogicalPosition::new(x, y));
        let _ = window.set_always_on_top(true);
    } else {
        let (saved_size, saved_position, saved_maximized) = {
            let mut mode = state
                .window_mode
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                mode.saved_size.take(),
                mode.saved_position.take(),
                mode.saved_maximized,
            )
        };

        let _ = window.set_min_size(Some(LogicalSize::new(
            NORMAL_MIN_WIDTH,
            NORMAL_MIN_HEIGHT,
        )));
        if let Some(size) = saved_size {
            let _ = window.set_size(size);
        } else {
            let _ = window.set_size(LogicalSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT));
        }
        if let Some(position) = saved_position {
            let _ = window.set_position(position);
        }
        ensure_visible(&window);
        if saved_maximized {
            let _ = window.maximize();
        }
        let _ = window.set_always_on_top(true);

        {
            let mut mode = state
                .window_mode
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            mode.collapsed = false;
        }
    }

    let info = current_info(app, state);
    let _ = app.emit("window-mode-changed", info.clone());
    info
}
