use std::sync::{Mutex, OnceLock};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Manager, Wry};

use crate::state::AppState;

static STOP_LISTENING_ITEM: OnceLock<Mutex<Option<MenuItem<Wry>>>> = OnceLock::new();

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        crate::window_mode::ensure_visible(&window);
        let _ = window.set_always_on_top(true);
        #[cfg(not(target_os = "windows"))]
        let _ = window.set_focus();
    }
}

pub fn set_stop_listening_enabled(_app: &AppHandle, enabled: bool) {
    let item = STOP_LISTENING_ITEM
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some(item) = item {
        let _ = item.set_enabled(enabled);
        let text = if enabled {
            "Stop listening"
        } else {
            "Stop listening (not active)"
        };
        let _ = item.set_text(text);
    }
}

pub fn setup_tray(app: &mut App, product_name: &str) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "tray-show", "Show", true, None::<&str>)?;
    let stop_item = MenuItem::with_id(
        app,
        "tray-stop-listening",
        "Stop listening (not active)",
        false,
        None::<&str>,
    )?;
    {
        let mut slot = STOP_LISTENING_ITEM
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(stop_item.clone());
    }
    let separator = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray-quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &stop_item, &separator, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id("main-tray")
        .tooltip(product_name)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "tray-show" => show_main_window(app),
            "tray-stop-listening" => crate::listening::request_stop_from_tray(app),
            "tray-quit" => {
                {
                    let state = app.state::<AppState>();
                    crate::session::cleanup_all(state.inner());
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}
