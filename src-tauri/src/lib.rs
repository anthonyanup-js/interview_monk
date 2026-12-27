mod alpha;
mod answer;
mod audio;
mod automation;
mod capture;
mod catalog;
mod commands;
mod context;
mod decisions;
mod deepgram;
mod detection;
mod documents;
mod glossary;
mod interview;
mod listening;
#[cfg(all(test, target_os = "windows"))]
mod live_audio_test;
mod metrics;
mod profile;
mod screenshot;
#[cfg(target_os = "macos")]
mod screenshot_macos;
#[cfg(target_os = "windows")]
mod screenshot_windows;
mod session;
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

    let builder = WebviewWindowBuilder::from_config(app.handle(), &window_config)?;
    // Show without activation on Windows. Only explicit keyboard input requests focus.
    #[cfg(target_os = "windows")]
    let builder = builder.focused(false).visible(true);
    let window = builder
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
        window_mode::install_mouse_activation(&window)?;
        let _ = window.with_webview(|webview| unsafe {
            if let Ok(core) = webview.controller().CoreWebView2() {
                if let Ok(settings) = core.Settings() {
                    let _ = settings.SetAreDefaultContextMenusEnabled(false);
                }
            }
        });
    }

    let capture_protection = capture::apply_capture_protection(&window);
    // Keep existing local profiles and saved keys under their original storage name.
    let app_id = "com.ej-anthony_anup.interview_monk".to_string();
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

    #[cfg(not(target_os = "windows"))]
    {
        let _ = window.set_always_on_top(true);
        window.show()?;
        window.set_focus()?;
    }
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
            commands::start_session,
            commands::end_session,
            commands::get_session_snapshot,
            commands::get_session_review_documents,
            commands::send_question,
            commands::abort_answer,
            commands::retry_answer,
            commands::begin_note_edit,
            commands::save_i_said,
            commands::remove_i_said,
            commands::confirm_used_answer,
            commands::select_session_project,
            commands::set_project_technology_choice,
            commands::add_project_correction,
            commands::undo_project_correction,
            commands::acknowledge_grounding_conflict,
            commands::set_response_override,
            commands::set_session_language,
            commands::set_prefer_low_latency,
            commands::set_gemini_thinking,
            commands::set_session_model,
            commands::widen_session_scope,
            commands::list_audio_sources,
            commands::select_listening_source,
            commands::start_listening,
            commands::stop_listening,
            commands::edit_speech_draft,
            commands::prioritize_transcript,
            commands::clear_speech_draft,
            commands::apply_speech_correction,
            commands::set_session_auto_send,
            commands::set_session_detector,
            commands::send_now,
            commands::send_queued_automatic,
            commands::clear_queued_automatic,
            commands::merge_and_regenerate,
            commands::list_screen_sources,
            commands::begin_screenshot,
            commands::capture_screenshot,
            commands::capture_top_screenshot,
            commands::cancel_screenshot,
            commands::remove_screenshot,
            commands::set_session_paused,
            commands::get_screenshot_preview,
            commands::sync_session_clock,
            commands::ack_ui_render,
            commands::set_question_missed,
            commands::quit_app
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                {
                    let state = window.app_handle().state::<AppState>();
                    session::cleanup_all(state.inner());
                }
                window.app_handle().exit(0);
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
