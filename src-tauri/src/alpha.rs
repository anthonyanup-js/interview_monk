use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::shortcuts::ShortcutAction;
use crate::state::{AppState, ALPHA_STEP, DEFAULT_ALPHA};

#[derive(Clone, Serialize)]
pub struct AlphaChanged {
    pub alpha: f64,
}

fn rounded_alpha(value: f64) -> f64 {
    (value.clamp(0.0, 1.0) * 100.0).round() / 100.0
}

pub fn apply_alpha_action(app: &AppHandle, state: &AppState, action: ShortcutAction) -> f64 {
    let alpha = {
        let mut current = state
            .alpha
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = match action {
            ShortcutAction::DecreaseAlpha => rounded_alpha(*current - ALPHA_STEP),
            ShortcutAction::IncreaseAlpha => rounded_alpha(*current + ALPHA_STEP),
            ShortcutAction::ResetAlpha => DEFAULT_ALPHA,
            ShortcutAction::ToggleCollapsed | ShortcutAction::TakeScreenshot => *current,
        };
        *current
    };
    let _ = app.emit("alpha-changed", AlphaChanged { alpha });
    alpha
}
