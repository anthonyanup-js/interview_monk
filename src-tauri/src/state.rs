use std::sync::Mutex;

use serde::Serialize;
use tauri::{PhysicalPosition, PhysicalSize};

use crate::session::SessionStore;
use crate::setup::SetupState;
use crate::shortcuts::ShortcutRegistry;

pub const DEFAULT_ALPHA: f64 = 0.96;
pub const ALPHA_STEP: f64 = 0.10;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureProtection {
    pub message: String,
    pub detail: Option<String>,
    pub excluded: bool,
}

pub struct WindowModeState {
    pub collapsed: bool,
    pub saved_size: Option<PhysicalSize<u32>>,
    pub saved_position: Option<PhysicalPosition<i32>>,
    pub saved_maximized: bool,
}

impl Default for WindowModeState {
    fn default() -> Self {
        Self {
            collapsed: false,
            saved_size: None,
            saved_position: None,
            saved_maximized: false,
        }
    }
}

pub struct AppState {
    pub app_id: String,
    pub platform: &'static str,
    pub product_name: String,
    pub capture_protection: CaptureProtection,
    pub alpha: Mutex<f64>,
    pub shortcuts: Mutex<ShortcutRegistry>,
    pub window_mode: Mutex<WindowModeState>,
    pub setup: Mutex<SetupState>,
    pub session: Mutex<SessionStore>,
}

impl AppState {
    pub fn new(
        app_id: String,
        product_name: String,
        capture_protection: CaptureProtection,
    ) -> Self {
        let platform = platform_name();
        Self {
            app_id,
            platform,
            product_name,
            capture_protection,
            alpha: Mutex::new(DEFAULT_ALPHA),
            shortcuts: Mutex::new(ShortcutRegistry::new(platform)),
            window_mode: Mutex::new(WindowModeState::default()),
            setup: Mutex::new(SetupState::default()),
            session: Mutex::new(SessionStore::default()),
        }
    }
}

pub fn platform_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "other"
    }
}
