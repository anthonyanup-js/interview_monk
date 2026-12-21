use std::time::Instant;

use serde::Serialize;

use crate::state::platform_name;

pub const MAX_IMAGE_BYTES: usize = 2_000_000;
pub const MAX_IMAGE_LONG_EDGE: u32 = 1920;
const MIN_IMAGE_LONG_EDGE: u32 = 960;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenSourceKind {
    Display,
    Window,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenPermissionState {
    Granted,
    NotRequired,
    Prompt,
    Denied,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenSource {
    pub id: String,
    pub kind: ScreenSourceKind,
    pub name: String,
    pub detail: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub is_default: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenSourceCatalog {
    pub platform: String,
    pub supported: bool,
    pub permission: ScreenPermissionState,
    pub reason: Option<String>,
    pub displays: Vec<ScreenSource>,
    pub windows: Vec<ScreenSource>,
    pub default_display_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenCaptureErrorKind {
    Unsupported,
    PermissionDenied,
    Cancelled,
    Unavailable,
    BlankContent,
    InvalidFrame,
    EncodeFailed,
    Internal,
}

#[derive(Clone, Debug)]
pub struct ScreenCaptureError {
    pub kind: ScreenCaptureErrorKind,
    pub message: String,
}

impl ScreenCaptureError {
    pub fn new(kind: ScreenCaptureErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub struct EncodedImage {
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub preparation_ms: u64,
}

pub fn unsupported_catalog(reason: &str) -> ScreenSourceCatalog {
    ScreenSourceCatalog {
        platform: platform_name().to_string(),
        supported: false,
        permission: ScreenPermissionState::Denied,
        reason: Some(reason.to_string()),
        displays: Vec::new(),
        windows: Vec::new(),
        default_display_id: None,
    }
}

pub fn list_sources() -> ScreenSourceCatalog {
    #[cfg(target_os = "windows")]
    {
        crate::screenshot_windows::list_sources()
    }
    #[cfg(target_os = "macos")]
    {
        crate::screenshot_macos::list_sources()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        unsupported_catalog("Screenshot capture is available on Windows and macOS only.")
    }
}

pub fn top_window_source() -> Result<(String, String), ScreenCaptureError> {
    #[cfg(target_os = "windows")]
    {
        crate::screenshot_windows::top_window_source()
    }
    #[cfg(target_os = "macos")]
    {
        crate::screenshot_macos::top_window_source()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unsupported,
            "Screenshot capture is available on Windows and macOS only.",
        ))
    }
}

pub fn capture_source(source_id: &str) -> Result<RawFrame, ScreenCaptureError> {
    #[cfg(target_os = "windows")]
    {
        crate::screenshot_windows::capture_source(source_id)
    }
    #[cfg(target_os = "macos")]
    {
        crate::screenshot_macos::capture_source(source_id)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = source_id;
        Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unsupported,
            "Screenshot capture is available on Windows and macOS only.",
        ))
    }
}

pub fn estimated_image_tokens(width: u32, height: u32) -> u64 {
    let pixels = (width as u64).saturating_mul(height as u64);
    (pixels / 750).max(258)
}

fn same_pixel(left: &[u8], right: &[u8]) -> bool {
    left[0] == right[0] && left[1] == right[1] && left[2] == right[2] && left[3] == right[3]
}

fn frame_is_blank(rgba: &[u8]) -> bool {
    if rgba.len() < 4 {
        return true;
    }
    let first = &rgba[0..4];
    for pixel in rgba.chunks_exact(4) {
        if !same_pixel(first, pixel) {
            return false;
        }
    }
    true
}

pub fn encode_frame(mut frame: RawFrame, cancel: Option<&std::sync::atomic::AtomicBool>) -> Result<EncodedImage, ScreenCaptureError> {
    let preparation_started = Instant::now();
    if frame.width == 0 || frame.height == 0 {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::InvalidFrame,
            "The selected display or window returned an empty frame.",
        ));
    }
    if frame.width > 16_384
        || frame.height > 16_384
        || (frame.width as u64).saturating_mul(frame.height as u64) > 64 * 1024 * 1024
    {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::InvalidFrame,
            "The selected display or window returned a frame that is too large to process safely.",
        ));
    }
    let expected = (frame.width as usize)
        .saturating_mul(frame.height as usize)
        .saturating_mul(4);
    if expected != frame.rgba.len() {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::InvalidFrame,
            "The captured frame had an unexpected size.",
        ));
    }
    if frame_is_blank(frame.rgba.as_slice()) {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::BlankContent,
            "The selected display or window returned blank or protected content. Nothing was captured.",
        ));
    }
    if cancel
        .map(|token| token.load(std::sync::atomic::Ordering::SeqCst))
        .unwrap_or(false)
    {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::Cancelled,
            "The screenshot capture was superseded.",
        ));
    }
    for pixel in frame.rgba.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    let width = frame.width;
    let height = frame.height;
    let original = image::RgbaImage::from_raw(width, height, frame.rgba).ok_or_else(|| {
        ScreenCaptureError::new(
            ScreenCaptureErrorKind::InvalidFrame,
            "The captured frame could not be decoded.",
        )
    })?;
    let original_long_edge = width.max(height);
    let mut long_edge = original_long_edge.min(MAX_IMAGE_LONG_EDGE);
    let mut attempt = 0u8;
    loop {
        if cancel
            .map(|token| token.load(std::sync::atomic::Ordering::SeqCst))
            .unwrap_or(false)
        {
            return Err(ScreenCaptureError::new(
                ScreenCaptureErrorKind::Cancelled,
                "The screenshot capture was superseded.",
            ));
        }
        let (target_width, target_height) = if original_long_edge > long_edge && long_edge > 0 {
            let scale = long_edge as f64 / original_long_edge as f64;
            (
                ((width as f64 * scale).round() as u32).max(1),
                ((height as f64 * scale).round() as u32).max(1),
            )
        } else {
            (width, height)
        };
        let source_dynamic = image::DynamicImage::ImageRgba8(original.clone());
        let resized =
            if target_width == width && target_height == height {
                source_dynamic
            } else {
                source_dynamic.resize_exact(
                    target_width,
                    target_height,
                    image::imageops::FilterType::Lanczos3,
                )
            };
        let mut png_cursor = std::io::Cursor::new(Vec::new());
        if resized
            .write_to(&mut png_cursor, image::ImageFormat::Png)
            .is_ok()
        {
            let png_bytes = png_cursor.into_inner();
            if png_bytes.len() <= MAX_IMAGE_BYTES {
                return Ok(EncodedImage {
                    mime_type: "image/png".to_string(),
                    width: target_width,
                    height: target_height,
                    bytes: png_bytes,
                    preparation_ms: preparation_started.elapsed().as_millis() as u64,
                });
            }
        }
        let rgb = image::DynamicImage::ImageRgb8(resized.to_rgb8());
        let mut jpeg_cursor = std::io::Cursor::new(Vec::new());
        if rgb
            .write_to(&mut jpeg_cursor, image::ImageFormat::Jpeg)
            .is_ok()
        {
            let jpeg_bytes = jpeg_cursor.into_inner();
            if jpeg_bytes.len() <= MAX_IMAGE_BYTES {
                return Ok(EncodedImage {
                    mime_type: "image/jpeg".to_string(),
                    width: target_width,
                    height: target_height,
                    bytes: jpeg_bytes,
                    preparation_ms: preparation_started.elapsed().as_millis() as u64,
                });
            }
        }
        attempt += 1;
        if attempt >= 4 || long_edge <= MIN_IMAGE_LONG_EDGE {
            break;
        }
        long_edge = ((long_edge as f64) * 0.78).round() as u32;
        long_edge = long_edge.max(MIN_IMAGE_LONG_EDGE);
    }
    Err(ScreenCaptureError::new(
        ScreenCaptureErrorKind::EncodeFailed,
        "The captured frame could not be encoded within the local size limit.",
    ))
}
