use tauri::WebviewWindow;

use crate::state::CaptureProtection;

#[cfg(target_os = "windows")]
pub fn apply_capture_protection(window: &WebviewWindow) -> CaptureProtection {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
    };

    const REJECTED_DETAIL: &str = "The system rejected the capture exclusion request.";
    const UNSUPPORTED_DETAIL: &str = "Requires Windows 10 version 2004 or later.";

    fn unavailable(detail: &str) -> CaptureProtection {
        CaptureProtection {
            message: "Capture protection unavailable".to_string(),
            detail: Some(detail.to_string()),
            excluded: false,
        }
    }

    let version = windows_version::OsVersion::current();
    if version < windows_version::OsVersion::new(10, 0, 0, 19041) {
        return unavailable(UNSUPPORTED_DETAIL);
    }

    let hwnd = match window.hwnd() {
        Ok(hwnd) => hwnd,
        Err(_) => return unavailable(REJECTED_DETAIL),
    };

    let applied = unsafe {
        if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err() {
            false
        } else {
            let mut affinity = 0u32;
            GetWindowDisplayAffinity(hwnd, &mut affinity as *mut u32).is_ok()
                && affinity == WDA_EXCLUDEFROMCAPTURE.0
        }
    };

    if applied {
        CaptureProtection {
            message: "Exclusion requested".to_string(),
            detail: None,
            excluded: true,
        }
    } else {
        unavailable(REJECTED_DETAIL)
    }
}

#[cfg(target_os = "macos")]
pub fn apply_capture_protection(_window: &WebviewWindow) -> CaptureProtection {
    CaptureProtection {
        message: "May appear in screen shares".to_string(),
        detail: Some("Share only the intended other window.".to_string()),
        excluded: false,
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn apply_capture_protection(_window: &WebviewWindow) -> CaptureProtection {
    CaptureProtection {
        message: "Capture protection unavailable".to_string(),
        detail: None,
        excluded: false,
    }
}
