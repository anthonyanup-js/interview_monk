use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{
    Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutEvent, ShortcutState,
};

use crate::alpha::apply_alpha_action;
use crate::state::AppState;

const CONFLICT_ERROR: &str = "In use by another application or unavailable.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutAction {
    DecreaseAlpha,
    IncreaseAlpha,
    ResetAlpha,
    ToggleCollapsed,
    TakeScreenshot,
}

impl ShortcutAction {
    pub const ALL: [Self; 5] = [
        Self::DecreaseAlpha,
        Self::IncreaseAlpha,
        Self::ResetAlpha,
        Self::ToggleCollapsed,
        Self::TakeScreenshot,
    ];

    pub fn default_accelerator(self) -> &'static str {
        match self {
            Self::DecreaseAlpha => "CommandOrControl+Shift+ArrowDown",
            Self::IncreaseAlpha => "CommandOrControl+Shift+ArrowUp",
            Self::ResetAlpha => "CommandOrControl+Shift+0",
            Self::ToggleCollapsed => "CommandOrControl+Shift+C",
            Self::TakeScreenshot => "CommandOrControl+Shift+X",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DecreaseAlpha => "Decrease opacity",
            Self::IncreaseAlpha => "Increase opacity",
            Self::ResetAlpha => "Reset opacity",
            Self::ToggleCollapsed => "Collapse or restore window",
            Self::TakeScreenshot => "Take screenshot",
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutInfo {
    pub action: ShortcutAction,
    pub label: &'static str,
    pub accelerator: String,
    pub display: String,
    pub key_code: String,
    pub ctrl: bool,
    pub meta: bool,
    pub alt: bool,
    pub shift: bool,
    pub global_registered: bool,
    pub error: Option<String>,
    pub is_default: bool,
}

#[derive(Clone)]
struct ShortcutBinding {
    accelerator: String,
    shortcut: Shortcut,
    display: String,
    registered: bool,
    error: Option<String>,
}

pub struct ShortcutRegistry {
    bindings: BTreeMap<ShortcutAction, ShortcutBinding>,
    by_id: HashMap<u32, ShortcutAction>,
    held: HashSet<ShortcutAction>,
    capture_active: bool,
}

impl ShortcutRegistry {
    pub fn new(platform: &str) -> Self {
        let mut bindings = BTreeMap::new();
        for action in ShortcutAction::ALL {
            let accelerator = action.default_accelerator().to_string();
            let shortcut = default_shortcut(action);
            bindings.insert(
                action,
                ShortcutBinding {
                    accelerator,
                    shortcut,
                    display: display_shortcut(&shortcut, platform),
                    registered: false,
                    error: None,
                },
            );
        }
        Self {
            bindings,
            by_id: HashMap::new(),
            held: HashSet::new(),
            capture_active: false,
        }
    }

    pub fn infos(&self) -> Vec<ShortcutInfo> {
        ShortcutAction::ALL
            .iter()
            .filter_map(|action| {
                self.bindings
                    .get(action)
                    .map(|binding| info_from(*action, binding))
            })
            .collect()
    }
}

fn default_shortcut(action: ShortcutAction) -> Shortcut {
    action
        .default_accelerator()
        .parse::<Shortcut>()
        .expect("default shortcut accelerator must be valid")
}

fn info_from(action: ShortcutAction, binding: &ShortcutBinding) -> ShortcutInfo {
    ShortcutInfo {
        action,
        label: action.label(),
        accelerator: binding.accelerator.clone(),
        display: binding.display.clone(),
        key_code: format!("{:?}", binding.shortcut.key),
        ctrl: binding.shortcut.mods.contains(Modifiers::CONTROL),
        meta: binding.shortcut.mods.contains(Modifiers::SUPER),
        alt: binding.shortcut.mods.contains(Modifiers::ALT),
        shift: binding.shortcut.mods.contains(Modifiers::SHIFT),
        global_registered: binding.registered,
        error: binding.error.clone(),
        is_default: binding.shortcut == default_shortcut(action),
    }
}

fn key_label(code: Code) -> String {
    match code {
        Code::ArrowUp => "Up".to_string(),
        Code::ArrowDown => "Down".to_string(),
        Code::ArrowLeft => "Left".to_string(),
        Code::ArrowRight => "Right".to_string(),
        Code::Space => "Space".to_string(),
        Code::Enter | Code::NumpadEnter => "Enter".to_string(),
        Code::Escape => "Esc".to_string(),
        Code::Tab => "Tab".to_string(),
        Code::Backspace => "Backspace".to_string(),
        Code::Delete => "Delete".to_string(),
        Code::Home => "Home".to_string(),
        Code::End => "End".to_string(),
        Code::PageUp => "PageUp".to_string(),
        Code::PageDown => "PageDown".to_string(),
        Code::Insert => "Insert".to_string(),
        _ => {
            let name = format!("{code:?}");
            if let Some(letter) = name.strip_prefix("Key") {
                if letter.len() == 1 {
                    return letter.to_string();
                }
            }
            if let Some(digit) = name.strip_prefix("Digit") {
                if digit.len() == 1 {
                    return digit.to_string();
                }
            }
            name
        }
    }
}

fn display_shortcut(shortcut: &Shortcut, platform: &str) -> String {
    let mut parts = Vec::new();
    if shortcut.mods.contains(Modifiers::CONTROL) {
        parts.push("Ctrl".to_string());
    }
    if shortcut.mods.contains(Modifiers::SUPER) {
        parts.push(if platform == "macos" {
            "Cmd".to_string()
        } else {
            "Super".to_string()
        });
    }
    if shortcut.mods.contains(Modifiers::ALT) {
        parts.push("Alt".to_string());
    }
    if shortcut.mods.contains(Modifiers::SHIFT) {
        parts.push("Shift".to_string());
    }
    parts.push(key_label(shortcut.key));
    parts.join("+")
}

fn is_reserved(shortcut: &Shortcut) -> bool {
    let primary = shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::SUPER);
    shortcut.key == Code::F5 || (primary && shortcut.key == Code::KeyR)
}

fn parse_accelerator(accelerator: &str) -> Result<Shortcut, String> {
    let trimmed = accelerator.trim();
    if trimmed.is_empty() {
        return Err("Enter a shortcut.".to_string());
    }
    let shortcut = trimmed
        .parse::<Shortcut>()
        .map_err(|_| "That shortcut is not supported.".to_string())?;
    if shortcut.mods.is_empty() {
        return Err("Include Ctrl, Alt, Shift, or Cmd.".to_string());
    }
    if is_reserved(&shortcut) {
        return Err("That shortcut is reserved for reload protection.".to_string());
    }
    Ok(shortcut)
}

fn infos(state: &AppState) -> Vec<ShortcutInfo> {
    state
        .shortcuts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .infos()
}

pub fn register_defaults(app: &AppHandle, state: &AppState) {
    let items: Vec<(ShortcutAction, Shortcut)> = {
        let registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ShortcutAction::ALL
            .iter()
            .filter_map(|action| {
                registry
                    .bindings
                    .get(action)
                    .map(|binding| (*action, binding.shortcut))
            })
            .collect()
    };

    for (action, shortcut) in items {
        let result = app.global_shortcut().register(shortcut);
        let mut registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match result {
            Ok(()) => {
                if let Some(binding) = registry.bindings.get_mut(&action) {
                    binding.registered = true;
                    binding.error = None;
                }
                registry.by_id.insert(shortcut.id(), action);
            }
            Err(_) => {
                if let Some(binding) = registry.bindings.get_mut(&action) {
                    binding.registered = false;
                    binding.error = Some(CONFLICT_ERROR.to_string());
                }
                registry.by_id.remove(&shortcut.id());
            }
        }
    }
}

pub fn handle_global_shortcut(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    let state = match app.try_state::<AppState>() {
        Some(state) => state,
        None => return,
    };

    if event.state == ShortcutState::Pressed {
        let action = {
            let mut registry = state
                .shortcuts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let action = match registry.by_id.get(&shortcut.id()) {
                Some(action) => *action,
                None => return,
            };
            if !registry.held.insert(action) {
                return;
            }
            action
        };
        match action {
            ShortcutAction::TakeScreenshot => {
                let _ = app.emit("screenshot-shortcut", ());
            }
            ShortcutAction::ToggleCollapsed => {
                let _ = crate::window_mode::toggle_collapsed(app, state.inner());
            }
            _ => {
                let _ = apply_alpha_action(app, state.inner(), action);
            }
        }
    } else if event.state == ShortcutState::Released {
        let mut registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(action) = registry.by_id.get(&shortcut.id()).copied() {
            registry.held.remove(&action);
        }
    }
}

pub fn rebind_shortcut(
    app: &AppHandle,
    state: &AppState,
    action: ShortcutAction,
    accelerator: String,
) -> Result<Vec<ShortcutInfo>, String> {
    let trimmed = accelerator.trim();
    if trimmed.is_empty() {
        return Err("Enter a shortcut.".to_string());
    }
    let new_shortcut = parse_accelerator(trimmed)?;
    let accelerator = trimmed.to_string();

    let (old_shortcut, old_registered, capture_active) = {
        let registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let current = registry
            .bindings
            .get(&action)
            .ok_or_else(|| "Unknown shortcut action.".to_string())?;
        for (other_action, binding) in &registry.bindings {
            if *other_action != action && binding.shortcut == new_shortcut {
                return Err(format!(
                    "Already assigned to {}.",
                    other_action.label().to_lowercase()
                ));
            }
        }
        (
            current.shortcut,
            current.registered,
            registry.capture_active,
        )
    };

    let same = old_shortcut == new_shortcut;
    if same && old_registered && !capture_active {
        return Ok(infos(state));
    }

    if capture_active {
        let mut registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry.held.remove(&action);
        registry.by_id.remove(&old_shortcut.id());
        if let Some(binding) = registry.bindings.get_mut(&action) {
            binding.accelerator = accelerator;
            binding.shortcut = new_shortcut;
            binding.display = display_shortcut(&new_shortcut, state.platform);
            binding.registered = true;
            binding.error = None;
        }
        let updated = registry.infos();
        drop(registry);
        return Ok(updated);
    }

    match app.global_shortcut().register(new_shortcut) {
        Ok(()) => {
            if old_registered && !same {
                let _ = app.global_shortcut().unregister(old_shortcut);
            }
            {
                let mut registry = state
                    .shortcuts
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                registry.held.remove(&action);
                registry.by_id.remove(&old_shortcut.id());
                registry.by_id.insert(new_shortcut.id(), action);
                if let Some(binding) = registry.bindings.get_mut(&action) {
                    binding.accelerator = accelerator;
                    binding.shortcut = new_shortcut;
                    binding.display = display_shortcut(&new_shortcut, state.platform);
                    binding.registered = true;
                    binding.error = None;
                }
            }
            let updated = infos(state);
            let _ = app.emit("shortcuts-changed", updated.clone());
            Ok(updated)
        }
        Err(_) => {
            if same {
                let mut registry = state
                    .shortcuts
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                registry.by_id.remove(&old_shortcut.id());
                if let Some(binding) = registry.bindings.get_mut(&action) {
                    binding.registered = false;
                    binding.error = Some(CONFLICT_ERROR.to_string());
                }
                drop(registry);
                let updated = infos(state);
                let _ = app.emit("shortcuts-changed", updated);
            }
            Err("That shortcut is already in use or unavailable.".to_string())
        }
    }
}

pub fn suspend_shortcuts(app: &AppHandle, state: &AppState) -> Vec<ShortcutInfo> {
    let to_unregister: Vec<Shortcut> = {
        let mut registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if registry.capture_active {
            return registry.infos();
        }
        registry.capture_active = true;
        registry.by_id.clear();
        registry.held.clear();
        registry
            .bindings
            .values()
            .filter(|binding| binding.registered)
            .map(|binding| binding.shortcut)
            .collect()
    };
    for shortcut in to_unregister {
        let _ = app.global_shortcut().unregister(shortcut);
    }
    infos(state)
}

pub fn resume_shortcuts(app: &AppHandle, state: &AppState) -> Vec<ShortcutInfo> {
    let entries: Vec<(ShortcutAction, Shortcut)> = {
        let mut registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !registry.capture_active {
            return registry.infos();
        }
        registry.capture_active = false;
        registry.by_id.clear();
        registry.held.clear();
        registry
            .bindings
            .iter()
            .map(|(action, binding)| (*action, binding.shortcut))
            .collect()
    };

    for (action, shortcut) in entries {
        let result = app.global_shortcut().register(shortcut);
        let mut registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match result {
            Ok(()) => {
                if let Some(binding) = registry.bindings.get_mut(&action) {
                    binding.registered = true;
                    binding.error = None;
                }
                registry.by_id.insert(shortcut.id(), action);
            }
            Err(_) => {
                if let Some(binding) = registry.bindings.get_mut(&action) {
                    binding.registered = false;
                    binding.error = Some(CONFLICT_ERROR.to_string());
                }
            }
        }
    }

    let updated = infos(state);
    let _ = app.emit("shortcuts-changed", updated.clone());
    updated
}

pub fn reset_shortcuts(app: &AppHandle, state: &AppState) -> Vec<ShortcutInfo> {
    let old_shortcuts: Vec<Shortcut> = {
        let registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry
            .bindings
            .values()
            .filter(|binding| binding.registered)
            .map(|binding| binding.shortcut)
            .collect()
    };
    for shortcut in old_shortcuts {
        let _ = app.global_shortcut().unregister(shortcut);
    }

    let defaults: Vec<(ShortcutAction, Shortcut)> = {
        let mut registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry.capture_active = false;
        registry.by_id.clear();
        registry.held.clear();
        let mut items = Vec::with_capacity(ShortcutAction::ALL.len());
        for action in ShortcutAction::ALL {
            let shortcut = default_shortcut(action);
            let accelerator = action.default_accelerator().to_string();
            if let Some(binding) = registry.bindings.get_mut(&action) {
                binding.accelerator = accelerator;
                binding.shortcut = shortcut;
                binding.display = display_shortcut(&shortcut, state.platform);
                binding.registered = false;
                binding.error = None;
            }
            items.push((action, shortcut));
        }
        items
    };

    for (action, shortcut) in defaults {
        let result = app.global_shortcut().register(shortcut);
        let mut registry = state
            .shortcuts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match result {
            Ok(()) => {
                if let Some(binding) = registry.bindings.get_mut(&action) {
                    binding.registered = true;
                    binding.error = None;
                }
                registry.by_id.insert(shortcut.id(), action);
            }
            Err(_) => {
                if let Some(binding) = registry.bindings.get_mut(&action) {
                    binding.registered = false;
                    binding.error = Some(CONFLICT_ERROR.to_string());
                }
            }
        }
    }

    let updated = infos(state);
    let _ = app.emit("shortcuts-changed", updated.clone());
    updated
}
