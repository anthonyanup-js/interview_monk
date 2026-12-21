#![cfg(target_os = "windows")]

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::time::{Duration, Instant};

use windows::core::{factory, Interface, BOOL};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind,
    GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
};

use crate::screenshot::{
    RawFrame, ScreenCaptureError, ScreenCaptureErrorKind, ScreenPermissionState, ScreenSource,
    ScreenSourceCatalog, ScreenSourceKind,
};

impl From<windows::core::Error> for ScreenCaptureError {
    fn from(_: windows::core::Error) -> Self {
        ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unavailable,
            "Windows screen capture could not complete for the selected source.",
        )
    }
}

struct MonitorEntry {
    id: String,
    hmonitor: HMONITOR,
    device: String,
    width: u32,
    height: u32,
    primary: bool,
}

struct WindowEntry {
    id: String,
    hwnd: HWND,
    title: String,
    width: u32,
    height: u32,
}

fn ensure_winrt() {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
}

fn check_supported() -> Result<bool, ScreenCaptureError> {
    ensure_winrt();
    let version = windows_version::OsVersion::current();
    if version.build < 19041 {
        return Ok(false);
    }
    match unsafe { GraphicsCaptureSession::IsSupported() } {
        Ok(supported) => Ok(supported),
        Err(_) => Ok(true),
    }
}

fn request_capture_permission() -> Result<bool, ScreenCaptureError> {
    let supported = check_supported()?;
    if !supported {
        return Ok(false);
    }
    if let Ok(operation) =
        GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Programmatic)
    {
        match operation.join() {
            Ok(status) => {
                if status == AppCapabilityAccessStatus::DeniedBySystem
                    || status == AppCapabilityAccessStatus::DeniedByUser
                {
                    return Ok(false);
                }
            }
            Err(_) => {}
        }
    }
    Ok(true)
}

unsafe extern "system" fn enum_monitor(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let entries = unsafe { &mut *(lparam.0 as *mut Vec<MonitorEntry>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) }
        .as_bool()
    {
        let bounds = info.monitorInfo.rcMonitor;
        let width = (bounds.right - bounds.left).max(0) as u32;
        let height = (bounds.bottom - bounds.top).max(0) as u32;
        if width == 0 || height == 0 {
            return BOOL(1);
        }
        let device = String::from_utf16_lossy(&info.szDevice)
            .trim_matches('\0')
            .trim()
            .to_string();
        let id = format!("display:{:x}", hmonitor.0 as usize);
        entries.push(MonitorEntry {
            id,
            hmonitor,
            device,
            width,
            height,
            primary: (info.monitorInfo.dwFlags & 1) != 0,
        });
    }
    BOOL(1)
}

fn enumerate_monitors() -> Vec<MonitorEntry> {
    let mut entries: Vec<MonitorEntry> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor),
            LPARAM(&mut entries as *mut Vec<MonitorEntry> as isize),
        );
    }
    entries
}

fn window_bounds(hwnd: HWND) -> Option<(u32, u32)> {
    let mut rect = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok()
    };
    if !dwm_ok && unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return None;
    }
    let width = (rect.right - rect.left).max(0) as u32;
    let height = (rect.bottom - rect.top).max(0) as u32;
    (width > 0 && height > 0).then_some((width, height))
}

unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam.0 as *mut (u32, Vec<WindowEntry>)) };
    if hwnd.0.is_null() {
        return BOOL(1);
    }
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
        return BOOL(1);
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
    }
    if pid == 0 || pid == state.0 {
        return BOOL(1);
    }
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }
    let mut cloaked = 0u32;
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
        .is_ok()
    } && cloaked != 0
    {
        return BOOL(1);
    }
    let title_length = unsafe { GetWindowTextLengthW(hwnd) };
    if title_length <= 0 {
        return BOOL(1);
    }
    let mut buffer = vec![0u16; title_length as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, buffer.as_mut_slice()) };
    if copied <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buffer[..copied as usize])
        .trim()
        .to_string();
    if title.is_empty() {
        return BOOL(1);
    }
    let Some((width, height)) = window_bounds(hwnd) else {
        return BOOL(1);
    };
    if state.1.len() >= 200 {
        return BOOL(1);
    }
    state.1.push(WindowEntry {
        id: format!("window:{:x}", hwnd.0 as usize),
        hwnd,
        title,
        width,
        height,
    });
    BOOL(1)
}

fn enumerate_windows() -> Vec<WindowEntry> {
    let mut state = (unsafe { GetCurrentProcessId() }, Vec::<WindowEntry>::new());
    unsafe {
        let _ = EnumWindows(
            Some(enum_window),
            LPARAM(&mut state as *mut (u32, Vec<WindowEntry>) as isize),
        );
    }
    let mut windows = state.1;
    windows.sort_by(|left, right| {
        left.title
            .to_lowercase()
            .cmp(&right.title.to_lowercase())
    });
    windows
}

struct TopWindowSearch {
    own_pid: u32,
    found: Option<(String, String)>,
}

unsafe extern "system" fn enum_top_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let search = unsafe { &mut *(lparam.0 as *mut TopWindowSearch) };
    if search.found.is_some() || hwnd.0.is_null() {
        return BOOL(0);
    }
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
        return BOOL(1);
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
    }
    if pid == 0 || pid == search.own_pid {
        return BOOL(1);
    }
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return BOOL(1);
    }
    let mut class_buffer = [0u16; 128];
    let class_len = unsafe { GetClassNameW(hwnd, class_buffer.as_mut_slice()) };
    if class_len > 0 {
        let class_name = String::from_utf16_lossy(&class_buffer[..class_len as usize]);
        if matches!(
            class_name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "ForegroundStaging"
        ) {
            return BOOL(1);
        }
    }
    let mut cloaked = 0u32;
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
        .is_ok()
    } && cloaked != 0
    {
        return BOOL(1);
    }
    let title_length = unsafe { GetWindowTextLengthW(hwnd) };
    if title_length <= 0 {
        return BOOL(1);
    }
    let mut buffer = vec![0u16; title_length as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, buffer.as_mut_slice()) };
    if copied <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buffer[..copied as usize])
        .trim()
        .to_string();
    if title.is_empty() || window_bounds(hwnd).is_none() {
        return BOOL(1);
    }
    search.found = Some((format!("window:{:x}", hwnd.0 as usize), title));
    BOOL(0)
}

pub fn top_window_source() -> Result<(String, String), ScreenCaptureError> {
    if !check_supported()? {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unsupported,
            "Windows Graphics Capture is not available on this Windows build.",
        ));
    }
    let allowed = request_capture_permission().unwrap_or(false);
    if !allowed {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::PermissionDenied,
            "Screen capture permission was denied. Enable screen capture access in Windows privacy settings.",
        ));
    }
    let mut search = TopWindowSearch {
        own_pid: unsafe { GetCurrentProcessId() },
        found: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_top_window),
            LPARAM(&mut search as *mut TopWindowSearch as isize),
        );
    }
    search.found.ok_or_else(|| {
        ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unavailable,
            "No other visible window is available to capture.",
        )
    })
}

pub fn list_sources() -> ScreenSourceCatalog {
    let supported = check_supported().unwrap_or(false);
    if !supported {
        return crate::screenshot::unsupported_catalog(
            "Windows Graphics Capture is not available on this Windows build.",
        );
    }
    let allowed = request_capture_permission().unwrap_or(false);
    if !allowed {
        return ScreenSourceCatalog {
            platform: "windows".to_string(),
            supported: true,
            permission: ScreenPermissionState::Denied,
            reason: Some(
                "Screen capture permission was denied. Enable screen capture access in Windows privacy settings."
                    .to_string(),
            ),
            displays: Vec::new(),
            windows: Vec::new(),
            default_display_id: None,
        };
    }
    let monitors = enumerate_monitors();
    let mut under_pointer_id: Option<String> = None;
    unsafe {
        let mut point = POINT::default();
        if GetCursorPos(&mut point).is_ok() {
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            let id = format!("display:{:x}", monitor.0 as usize);
            if monitors.iter().any(|entry| entry.id == id) {
                under_pointer_id = Some(id);
            }
        }
    }
    let default_display_id = under_pointer_id
        .clone()
        .or_else(|| monitors.iter().find(|entry| entry.primary).map(|entry| entry.id.clone()))
        .or_else(|| monitors.first().map(|entry| entry.id.clone()));
    let displays = monitors
        .iter()
        .map(|entry| {
            let is_default = default_display_id.as_deref() == Some(entry.id.as_str());
            let name = if entry.primary {
                "Primary display".to_string()
            } else if !entry.device.is_empty() {
                entry.device.clone()
            } else {
                "Display".to_string()
            };
            let detail = format!(
                "{}×{}{}",
                entry.width,
                entry.height,
                if under_pointer_id.as_deref() == Some(entry.id.as_str()) {
                    " · under pointer"
                } else if is_default {
                    " · default"
                } else {
                    ""
                }
            );
            ScreenSource {
                id: entry.id.clone(),
                kind: ScreenSourceKind::Display,
                name,
                detail: Some(detail),
                width: Some(entry.width),
                height: Some(entry.height),
                is_default,
            }
        })
        .collect();
    let windows = enumerate_windows()
        .into_iter()
        .map(|entry| ScreenSource {
            id: entry.id,
            kind: ScreenSourceKind::Window,
            name: entry.title,
            detail: Some(format!("{}×{}", entry.width, entry.height)),
            width: Some(entry.width),
            height: Some(entry.height),
            is_default: false,
        })
        .collect();
    ScreenSourceCatalog {
        platform: "windows".to_string(),
        supported: true,
        permission: ScreenPermissionState::Granted,
        reason: None,
        displays,
        windows,
        default_display_id,
    }
}

fn parse_source_id(source_id: &str) -> Result<(bool, usize), ScreenCaptureError> {
    if let Some(rest) = source_id.strip_prefix("display:") {
        let value = usize::from_str_radix(rest, 16).map_err(|_| {
            ScreenCaptureError::new(
                ScreenCaptureErrorKind::InvalidFrame,
                "That display source is no longer valid.",
            )
        })?;
        return Ok((true, value));
    }
    if let Some(rest) = source_id.strip_prefix("window:") {
        let value = usize::from_str_radix(rest, 16).map_err(|_| {
            ScreenCaptureError::new(
                ScreenCaptureErrorKind::InvalidFrame,
                "That window source is no longer valid.",
            )
        })?;
        return Ok((false, value));
    }
    Err(ScreenCaptureError::new(
        ScreenCaptureErrorKind::InvalidFrame,
        "That screenshot source is not recognized.",
    ))
}

fn resolve_item(source_id: &str) -> Result<GraphicsCaptureItem, ScreenCaptureError> {
    let (is_display, raw) = parse_source_id(source_id)?;
    let interop: IGraphicsCaptureItemInterop =
        factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    if is_display {
        let hmonitor = HMONITOR(raw as *mut c_void);
        if !enumerate_monitors().iter().any(|entry| entry.hmonitor == hmonitor) {
            return Err(ScreenCaptureError::new(
                ScreenCaptureErrorKind::Unavailable,
                "The selected display is no longer available.",
            ));
        }
        Ok(unsafe { interop.CreateForMonitor::<GraphicsCaptureItem>(hmonitor) }?)
    } else {
        let hwnd = HWND(raw as *mut c_void);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
        {
            return Err(ScreenCaptureError::new(
                ScreenCaptureErrorKind::Unavailable,
                "The selected window is no longer available.",
            ));
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
        }
        if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
            return Err(ScreenCaptureError::new(
                ScreenCaptureErrorKind::Unavailable,
                "That window cannot be captured.",
            ));
        }
        Ok(unsafe { interop.CreateForWindow::<GraphicsCaptureItem>(hwnd) }?)
    }
}

pub fn capture_source(source_id: &str) -> Result<RawFrame, ScreenCaptureError> {
    if !check_supported()? {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unsupported,
            "Windows Graphics Capture is not available on this Windows build.",
        ));
    }
    let item = resolve_item(source_id)?;
    let item_size = unsafe { item.Size() }?;
    if item_size.Width <= 0 || item_size.Height <= 0 {
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::InvalidFrame,
            "The selected source returned an empty frame.",
        ));
    }

    let mut d3d_device: Option<ID3D11Device> = None;
    let mut d3d_context: Option<ID3D11DeviceContext> = None;
    let feature_levels = [D3D_FEATURE_LEVEL_11_0];
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE(ptr::null_mut()),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(feature_levels.as_slice()),
            D3D11_SDK_VERSION,
            Some(&mut d3d_device as *mut Option<ID3D11Device>),
            None,
            Some(&mut d3d_context as *mut Option<ID3D11DeviceContext>),
        )?;
    }
    let d3d_device = d3d_device.ok_or_else(|| {
        ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unavailable,
            "A Direct3D device could not be created for screen capture.",
        )
    })?;
    let d3d_context = d3d_context.ok_or_else(|| {
        ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unavailable,
            "A Direct3D context could not be created for screen capture.",
        )
    })?;

    let dxgi_device: IDXGIDevice = d3d_device.cast()?;
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }?;
    let winrt_device: IDirect3DDevice = inspectable.cast()?;
    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        item_size,
    )?;
    let session = frame_pool.CreateCaptureSession(&item)?;
    let _ = session.SetIsCursorCaptureEnabled(false);
    let _ = session.SetIsBorderRequired(false);
    session.StartCapture()?;

    let deadline = Instant::now() + Duration::from_secs(3);
    let frame = loop {
        match frame_pool.TryGetNextFrame() {
            Ok(frame) => break frame,
            Err(_) => {
                if Instant::now() >= deadline {
                    let _ = session.Close();
                    let _ = frame_pool.Close();
                    return Err(ScreenCaptureError::new(
                        ScreenCaptureErrorKind::Unavailable,
                        "The selected display or window did not produce a frame. It may be protected or unavailable.",
                    ));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    };

    let surface = frame.Surface()?;
    let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
    let texture: ID3D11Texture2D = unsafe { access.GetInterface::<ID3D11Texture2D>() }?;
    let mut source_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        texture.GetDesc(&mut source_desc);
    }
    let width = source_desc.Width;
    let height = source_desc.Height;
    if width == 0
        || height == 0
        || width > 16_384
        || height > 16_384
        || (width as u64).saturating_mul(height as u64) > 64 * 1024 * 1024
    {
        let _ = frame.Close();
        let _ = session.Close();
        let _ = frame_pool.Close();
        return Err(ScreenCaptureError::new(
            ScreenCaptureErrorKind::InvalidFrame,
            "The selected source returned an empty or oversized frame.",
        ));
    }

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut staging: Option<ID3D11Texture2D> = None;
    unsafe {
        d3d_device.CreateTexture2D(
            &staging_desc,
            None,
            Some(&mut staging as *mut Option<ID3D11Texture2D>),
        )?;
    }
    let staging = staging.ok_or_else(|| {
        ScreenCaptureError::new(
            ScreenCaptureErrorKind::Unavailable,
            "The captured frame could not be read.",
        )
    })?;
    let source_resource: ID3D11Resource = texture.cast()?;
    let staging_resource: ID3D11Resource = staging.cast()?;
    unsafe {
        d3d_context.CopyResource(&staging_resource, &source_resource);
    }
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        d3d_context.Map(
            &staging_resource,
            0,
            D3D11_MAP_READ,
            0,
            Some(&mut mapped as *mut D3D11_MAPPED_SUBRESOURCE),
        )?;
    }
    let row_pitch = mapped.RowPitch as usize;
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    if !mapped.pData.is_null() && row_pitch >= width as usize * 4 {
        unsafe {
            let base = mapped.pData as *const u8;
            for row in 0..height as usize {
                let src = base.add(row * row_pitch);
                let dst_start = row * (width as usize) * 4;
                let dst = rgba.as_mut_ptr().add(dst_start);
                ptr::copy_nonoverlapping(src, dst, width as usize * 4);
                for column in 0..width as usize {
                    let offset = dst_start + column * 4;
                    rgba.swap(offset, offset + 2);
                }
            }
        }
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
    unsafe {
        d3d_context.Unmap(&staging_resource, 0);
    }
    let _ = frame.Close();
    let _ = session.Close();
    let _ = frame_pool.Close();

    Ok(RawFrame {
        width,
        height,
        rgba,
    })
}
