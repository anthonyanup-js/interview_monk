#![cfg(target_os = "macos")]

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;

use crate::screenshot::{
    RawFrame, ScreenCaptureError, ScreenCaptureErrorKind, ScreenPermissionState, ScreenSource,
    ScreenSourceCatalog, ScreenSourceKind,
};

type SourceCallback = extern "C" fn(
    kind: c_int,
    source_id: *const c_char,
    name: *const c_char,
    detail: *const c_char,
    width: c_int,
    height: c_int,
    is_default: c_int,
    context: *mut c_void,
);

unsafe extern "C" {
    fn im_macos_screen_supported() -> c_int;
    fn im_macos_list_screen_sources(
        callback: SourceCallback,
        context: *mut c_void,
        error_buffer: *mut c_char,
        error_length: usize,
    ) -> c_int;
    fn im_macos_capture_source(
        source_id: *const c_char,
        out_width: *mut c_int,
        out_height: *mut c_int,
        out_data: *mut *mut u8,
        error_buffer: *mut c_char,
        error_length: usize,
    ) -> c_int;
    fn im_macos_free_buffer(data: *mut u8);
    fn im_macos_top_window(
        out_source_id: *mut c_char,
        source_id_len: usize,
        out_name: *mut c_char,
        name_len: usize,
        error_buffer: *mut c_char,
        error_length: usize,
    ) -> c_int;
}

fn c_string(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned()
}

extern "C" fn collect_source(
    kind: c_int,
    source_id: *const c_char,
    name: *const c_char,
    detail: *const c_char,
    width: c_int,
    height: c_int,
    is_default: c_int,
    context: *mut c_void,
) {
    let list = unsafe { &mut *(context as *mut Vec<ScreenSource>) };
    let detail = c_string(detail);
    list.push(ScreenSource {
        id: c_string(source_id),
        kind: if kind == 0 {
            ScreenSourceKind::Display
        } else {
            ScreenSourceKind::Window
        },
        name: c_string(name),
        detail: if detail.is_empty() { None } else { Some(detail) },
        width: (width > 0).then_some(width as u32),
        height: (height > 0).then_some(height as u32),
        is_default: is_default != 0,
    });
}

pub fn list_sources() -> ScreenSourceCatalog {
    if unsafe { im_macos_screen_supported() } == 0 {
        return crate::screenshot::unsupported_catalog(
            "Screen capture requires macOS 14.0 or later on this Mac.",
        );
    }
    let mut sources: Vec<ScreenSource> = Vec::new();
    let mut error_buffer = [0 as c_char; 1024];
    let code = unsafe {
        im_macos_list_screen_sources(
            collect_source,
            &mut sources as *mut Vec<ScreenSource> as *mut c_void,
            error_buffer.as_mut_ptr(),
            error_buffer.len(),
        )
    };
    let message = c_string(error_buffer.as_ptr());
    if code == 1 {
        return ScreenSourceCatalog {
            platform: "macos".to_string(),
            supported: true,
            permission: ScreenPermissionState::Denied,
            reason: Some(if message.is_empty() {
                "Screen Recording permission is required in System Settings.".to_string()
            } else {
                message
            }),
            displays: Vec::new(),
            windows: Vec::new(),
            default_display_id: None,
        };
    }
    if code == 2 {
        return crate::screenshot::unsupported_catalog(if message.is_empty() {
            "Screen capture requires macOS 14.0 or later on this Mac."
        } else {
            message.as_str()
        });
    }
    if code != 0 {
        return ScreenSourceCatalog {
            platform: "macos".to_string(),
            supported: true,
            permission: ScreenPermissionState::Granted,
            reason: Some(if message.is_empty() {
                "Screen sources could not be listed.".to_string()
            } else {
                message
            }),
            displays: Vec::new(),
            windows: Vec::new(),
            default_display_id: None,
        };
    }
    let mut displays = Vec::new();
    let mut windows = Vec::new();
    for source in sources {
        match source.kind {
            ScreenSourceKind::Display => displays.push(source),
            ScreenSourceKind::Window => windows.push(source),
        }
    }
    displays.sort_by(|left, right| {
        right
            .is_default
            .cmp(&left.is_default)
            .then_with(|| left.name.cmp(&right.name))
    });
    windows.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    let default_display_id = displays
        .iter()
        .find(|entry| entry.is_default)
        .or_else(|| displays.first())
        .map(|entry| entry.id.clone());
    ScreenSourceCatalog {
        platform: "macos".to_string(),
        supported: true,
        permission: ScreenPermissionState::Granted,
        reason: None,
        displays,
        windows,
        default_display_id,
    }
}

pub fn top_window_source() -> Result<(String, String), ScreenCaptureError> {
    if unsafe { im_macos_screen_supported() } == 0 {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unsupported,
            "Screen capture requires macOS 14.0 or later on this Mac.",
        ));
    }
    let mut source_id = [0 as c_char; 64];
    let mut name = [0 as c_char; 256];
    let mut error_buffer = [0 as c_char; 1024];
    let code = unsafe {
        im_macos_top_window(
            source_id.as_mut_ptr(),
            source_id.len(),
            name.as_mut_ptr(),
            name.len(),
            error_buffer.as_mut_ptr(),
            error_buffer.len(),
        )
    };
    if code != 0 {
        let message = c_string(error_buffer.as_ptr());
        return Err(ScreenCaptureError::new(
            if code == 4 {
                ScreenCaptureErrorKind::Internal
            } else {
                ScreenCaptureErrorKind::Unavailable
            },
            if message.is_empty() {
                "No other visible window is available to capture.".to_string()
            } else {
                message
            },
        ));
    }
    let id = c_string(source_id.as_ptr());
    let title = c_string(name.as_ptr());
    if id.is_empty() {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unavailable,
            "No other visible window is available to capture.",
        ));
    }
    Ok((
        id,
        if title.is_empty() {
            "Window".to_string()
        } else {
            title
        },
    ))
}

pub fn capture_source(source_id: &str) -> Result<RawFrame, ScreenCaptureError> {
    if unsafe { im_macos_screen_supported() } == 0 {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unsupported,
            "Screen capture requires macOS 14.0 or later on this Mac.",
        ));
    }
    let value = CString::new(source_id).map_err(|_| {
        ScreenCaptureError::new(
            ScreenCaptureErrorKind::InvalidFrame,
            "The selected screen source is not recognized.",
        )
    })?;
    let mut width: c_int = 0;
    let mut height: c_int = 0;
    let mut data: *mut u8 = ptr::null_mut();
    let mut error_buffer = [0 as c_char; 1024];
    let code = unsafe {
        im_macos_capture_source(
            value.as_ptr(),
            &mut width,
            &mut height,
            &mut data,
            error_buffer.as_mut_ptr(),
            error_buffer.len(),
        )
    };
    let message = c_string(error_buffer.as_ptr());
    if code != 0 {
        unsafe {
            im_macos_free_buffer(data);
        }
        let kind = match code {
            1 => ScreenCaptureErrorKind::PermissionDenied,
            2 => ScreenCaptureErrorKind::Unsupported,
            3 => ScreenCaptureErrorKind::Unavailable,
            _ => ScreenCaptureErrorKind::Internal,
        };
        return Err(ScreenCaptureError::new(
            kind,
            if message.is_empty() {
                "The selected display or window could not be captured.".to_string()
            } else {
                message
            },
        ));
    }
    if width <= 0 || height <= 0 || data.is_null() {
        unsafe {
            im_macos_free_buffer(data);
        }
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::InvalidFrame,
            "The selected display or window returned an empty frame.",
        ));
    }
    let length = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let rgba = unsafe { std::slice::from_raw_parts(data, length).to_vec() };
    unsafe {
        im_macos_free_buffer(data);
    }
    Ok(RawFrame {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}
