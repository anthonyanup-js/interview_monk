mod alpha;
mod capture;
mod catalog;
mod commands;
mod documents;
mod interview;
mod profile;
mod setup;
mod shortcuts;
mod state;
mod tray;
mod vault;
mod window_mode;

use tauri::webview::NewWindowResponse;
use tauri::{Manager, WebviewWindowBuilder, WindowEvent};

use crate::state::AppState;

const RELOAD_GUARD_SCRIPT: &str = r#"
(() => {
  const isReload = (event) => {
    if (event.key === "F5" || event.code === "F5") return true;
    const primary = event.ctrlKey || event.metaKey;
    return primary && (event.code === "KeyR" || (event.key && event.key.toLowerCase() === "r"));
  };
  window.addEventListener("keydown", (event) => {
    if (!isReload(event)) return;
    event.preventDefault();
    event.stopPropagation();
  }, true);
  window.addEventListener("contextmenu", (event) => {
    const target = event.target;
    const editable = target instanceof HTMLElement && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable);
    if (!editable) event.preventDefault();
  }, true);
})();
"#;

fn setup_app(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    {
        app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    }

    let product_name = app
        .config()
        .product_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| app.package_info().name.clone());

    let window_config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .cloned()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "main window configuration missing",
            )
        })?;
    let app_handle = app.handle().clone();

    let window = WebviewWindowBuilder::from_config(app.handle(), &window_config)?
        .title(product_name.clone())
        .initialization_script(RELOAD_GUARD_SCRIPT)
        .on_navigation(|url| {
            if url.scheme() == "tauri" {
                return true;
            }
            if url.host_str() == Some("tauri.localhost") {
                return true;
            }
            if tauri::is_dev() {
                return matches!(url.host_str(), Some("localhost") | Some("127.0.0.1"))
                    && url.port_or_known_default() == Some(1420);
            }
            false
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;

    #[cfg(target_os = "windows")]
    {
        let _ = window.with_webview(|webview| unsafe {
            if let Ok(core) = webview.controller().CoreWebView2() {
                if let Ok(settings) = core.Settings() {
                    let _ = settings.SetAreDefaultContextMenusEnabled(false);
                }
            }
        });
    }

    let capture_protection = capture::apply_capture_protection(&window);
    let app_id = app.config().identifier.clone();
    app.manage(AppState::new(
        app_id,
        product_name.clone(),
        capture_protection,
    ));

    {
        let state = app.state::<AppState>();
        shortcuts::register_defaults(&app_handle, state.inner());
    }

    if tray::setup_tray(app, &product_name).is_err() {
        #[cfg(target_os = "windows")]
        {
            let _ = window.set_skip_taskbar(false);
        }
        #[cfg(target_os = "macos")]
        {
            let _ = app_handle.set_activation_policy(tauri::ActivationPolicy::Regular);
        }
    }

    let _ = window.set_always_on_top(true);
    window.show()?;
    window.set_focus()?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::<tauri::Wry>::new()
                .with_handler(shortcuts::handle_global_shortcut)
                .build(),
        )
        .setup(setup_app)
        .invoke_handler(tauri::generate_handler![
            commands::get_app_info,
            commands::adjust_alpha,
            commands::rebind_shortcut,
            commands::suspend_shortcuts,
            commands::resume_shortcuts,
            commands::reset_shortcuts,
            commands::toggle_window_collapsed,
            commands::set_window_collapsed,
            commands::check_username,
            commands::activate_profile,
            commands::set_manual_chat,
            commands::save_credential,
            commands::remove_credential,
            commands::reveal_credential,
            commands::select_provider,
            commands::discover_models,
            commands::cancel_catalog_discovery,
            commands::select_model,
            commands::extract_document,
            commands::set_interview_settings,
            commands::review_documents,
            commands::select_project,
            commands::quit_app
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                window.app_handle().exit(0);
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
