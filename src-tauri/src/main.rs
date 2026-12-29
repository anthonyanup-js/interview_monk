// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Ask the same WebView2 loader used by Tauri before starting any window,
    // single-instance handler, audio device or provider connection.
    #[cfg(all(windows, feature = "portable"))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-webview2")) {
        let available = tauri::webview_version().is_ok_and(|v| !v.trim().is_empty());
        std::process::exit(if available { 0 } else { 10 });
    }
    interview_monk_lib::run()
}
