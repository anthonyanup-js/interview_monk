use std::mem::ManuallyDrop;
use std::path::Path;
use std::ptr;
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{implement, Interface, BOOL, HRESULT, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HWND, LPARAM, RPC_E_CHANGED_MODE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, DEVICE_STATE_ACTIVE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM, eRender,
};
use windows::Win32::Media::KernelStreaming::KSDATAFORMAT_SUBTYPE_PCM;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PropVariantToBSTR, PROPVARIANT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, BLOB, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::VT_BLOB;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};

use crate::audio::{
    AudioSourceCatalog, AudioSourceKind, AudioSourceSummary, CaptureControl, CaptureErrorKind,
    CaptureEvent, CaptureSession, CaptureStartError, PcmProcessor, PlatformSource, ResolvedSource,
    SampleFormat,
};

const MIN_PROCESS_LOOPBACK_BUILD: u32 = 20_348;
const PROCESS_LOOPBACK_FORMAT_RATE: u32 = 44_100;
const PROCESS_LOOPBACK_CHANNELS: u16 = 2;

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn enter() -> Result<Self, CaptureStartError> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(CaptureStartError::new(
                CaptureErrorKind::Internal,
                "The Windows audio service could not be initialized.",
            ))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

struct AudioFormat {
    sample_rate: u32,
    channels: u16,
    format: SampleFormat,
    block_align: u16,
}

enum RawInput {
    Audio(Vec<u8>),
    Gap,
}

struct ActivationOutcome(Option<windows::core::IUnknown>);

// The COM activation callback hands the interface from the MTA callback to
// the waiting MTA capture thread.
unsafe impl Send for ActivationOutcome {}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationHandler {
    event: isize,
    outcome: Arc<Mutex<Option<Result<ActivationOutcome, i32>>>>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        activateoperation: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let outcome = unsafe {
            let mut activate_result = HRESULT(-1);
            let mut activated: Option<windows::core::IUnknown> = None;
            match activateoperation.ok() {
                Ok(operation) => match operation.GetActivateResult(&mut activate_result, &mut activated) {
                    Ok(()) if activate_result.is_ok() => match activated {
                        Some(interface) => Ok(ActivationOutcome(Some(interface))),
                        None => Err(-1),
                    },
                    Ok(()) => Err(activate_result.0),
                    Err(error) => Err(error.code().0),
                },
                Err(error) => Err(error.code().0),
            }
        };
        if let Ok(mut guard) = self.outcome.lock() {
            *guard = Some(outcome);
        }
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(HANDLE(self.event as *mut _));
        }
        Ok(())
    }
}

pub fn list_sources() -> AudioSourceCatalog {
    let _com = ComGuard::enter().ok();
    let (process_supported, process_reason) = process_loopback_support();
    let mut apps = if process_supported {
        enumerate_apps()
    } else {
        Vec::new()
    };
    apps.sort_by(|left, right| {
        right
            .is_call_app
            .cmp(&left.is_call_app)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    let devices = enumerate_output_devices();
    let output_supported = !devices.is_empty();
    AudioSourceCatalog {
        platform: "windows",
        process_capture_supported: process_supported,
        process_capture_reason: process_reason,
        output_capture_supported: output_supported,
        output_capture_reason: if output_supported {
            None
        } else {
            Some("No active Windows output device is available for loopback capture.".to_string())
        },
        apps,
        devices,
    }
}

fn process_loopback_support() -> (bool, Option<String>) {
    let version = windows_version::OsVersion::current();
    if version.build < MIN_PROCESS_LOOPBACK_BUILD {
        return (
            false,
            Some(format!(
                "Per-app capture requires Windows 10 build {} or later (this system reports build {}). Choose an output device instead.",
                MIN_PROCESS_LOOPBACK_BUILD, version.build
            )),
        );
    }
    let available = unsafe {
        let module_name: Vec<u16> = "mmdevapi.dll"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        GetModuleHandleW(PCWSTR(module_name.as_ptr()))
            .ok()
            .map(|module| {
                GetProcAddress(
                    module,
                    PCSTR(b"ActivateAudioInterfaceAsync\0".as_ptr() as *const u8),
                )
                .is_some()
            })
            .unwrap_or(false)
    };
    if !available {
        return (
            false,
            Some(
                "Windows process loopback activation is unavailable on this system. Choose an output device instead."
                    .to_string(),
            ),
        );
    }
    (true, None)
}

fn enumerate_apps() -> Vec<AudioSourceSummary> {
    let mut windows: Vec<(u32, String)> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_window_proc),
            LPARAM((&mut windows as *mut Vec<(u32, String)>) as isize),
        );
    }
    let own_pid = unsafe { GetCurrentProcessId() };
    let mut apps = Vec::new();
    for (pid, title) in windows {
        if pid == own_pid {
            continue;
        }
        let Ok((creation_time, image_path)) = process_identity(pid) else {
            continue;
        };
        let exe = Path::new(&image_path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Application")
            .to_string();
        let clean_title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let name = if clean_title.is_empty() {
            exe.clone()
        } else {
            let mut clipped: String = clean_title.chars().take(72).collect();
            if clean_title.chars().count() > 72 {
                clipped.push('…');
            }
            clipped
        };
        let lower = format!("{} {}", name, exe).to_lowercase();
        let is_call_app = [
            "zoom",
            "teams",
            "meet",
            "webex",
            "skype",
            "discord",
            "slack",
            "whatsapp",
            "telegram",
            "whereby",
            "bluejeans",
            "ringcentral",
            "gotomeeting",
        ]
        .iter()
        .any(|term| lower.contains(*term));
        apps.push(AudioSourceSummary {
            id: format!("win-process:{pid}:{creation_time}"),
            kind: AudioSourceKind::Process,
            name,
            detail: Some(format!("{exe} · PID {pid}")),
            is_call_app,
        });
    }
    apps
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return BOOL(1);
    }
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    if length <= 0 {
        return BOOL(1);
    }
    let mut buffer = vec![0u16; (length + 1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    if copied <= 0 {
        return BOOL(1);
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
    }
    if pid == 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buffer[..copied as usize]);
    let list = unsafe { &mut *(lparam.0 as *mut Vec<(u32, String)>) };
    if !list.iter().any(|(existing_pid, _)| *existing_pid == pid) {
        list.push((pid, title));
    }
    BOOL(1)
}

fn enumerate_output_devices() -> Vec<AudioSourceSummary> {
    let mut devices = Vec::new();
    let Ok(enumerator) = (unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(
            &MMDeviceEnumerator,
            None::<&windows::core::IUnknown>,
            CLSCTX_ALL,
        )
    }) else {
        return devices;
    };
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }) else {
        return devices;
    };
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    for index in 0..count {
        let Ok(device) = (unsafe { collection.Item(index) }) else {
            continue;
        };
        let Ok(id_ptr) = (unsafe { device.GetId() }) else {
            continue;
        };
        let endpoint_id = unsafe { id_ptr.to_string() }.unwrap_or_default();
        unsafe {
            CoTaskMemFree(Some(id_ptr.as_ptr() as *const _));
        }
        if endpoint_id.is_empty() {
            continue;
        }
        let name = device_friendly_name(&device).unwrap_or_else(|| "Output device".to_string());
        devices.push(AudioSourceSummary {
            id: format!("win-device:{endpoint_id}"),
            kind: AudioSourceKind::OutputDevice,
            name,
            detail: Some("Shared-mode WASAPI loopback · includes other system audio".to_string()),
            is_call_app: false,
        });
    }
    devices
}

fn device_friendly_name(device: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let mut value = store
            .GetValue(&PKEY_Device_FriendlyName as *const _)
            .ok()?;
        let name = PropVariantToBSTR(&value as *const PROPVARIANT)
            .ok()
            .and_then(|bstr| String::try_from(&bstr).ok());
        let _ = PropVariantClear(&mut value as *mut PROPVARIANT);
        name
    }
}

fn device_is_active(endpoint_id: &str) -> bool {
    let Ok(enumerator) = (unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(
            &MMDeviceEnumerator,
            None::<&windows::core::IUnknown>,
            CLSCTX_ALL,
        )
    }) else {
        return false;
    };
    let wide: Vec<u16> = endpoint_id.encode_utf16().chain(std::iter::once(0)).collect();
    let Ok(device) = (unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }) else {
        return false;
    };
    unsafe { device.GetState() }
        .map(|state| state == DEVICE_STATE_ACTIVE)
        .unwrap_or(false)
}

fn process_identity(pid: u32) -> Result<(u64, String), String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map_err(|_| "The selected app is not running or cannot be inspected.".to_string())?;
    let result = (|| {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe {
            GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
        }
        .map_err(|_| "The selected app identity could not be verified.".to_string())?;
        let mut buffer = vec![0u16; 32_768];
        let mut length = buffer.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )
        }
        .map_err(|_| "The selected app path could not be read.".to_string())?;
        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        let creation_time =
            ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
        Ok((creation_time, path))
    })();
    unsafe {
        let _ = CloseHandle(handle);
    }
    result
}

pub fn default_output_source_id() -> Result<String, CaptureStartError> {
    let _com = ComGuard::enter()?;
    let error = || CaptureStartError::new(CaptureErrorKind::SourceUnavailable, "No default speaker is available.");
    let enumerator = unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None::<&windows::core::IUnknown>, CLSCTX_ALL)
    }.map_err(|_| error())?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, windows::Win32::Media::Audio::eConsole) }.map_err(|_| error())?;
    let ptr = unsafe { device.GetId() }.map_err(|_| error())?;
    let id = unsafe { ptr.to_string() }.map_err(|_| error());
    unsafe { CoTaskMemFree(Some(ptr.as_ptr() as *const _)); }
    Ok(format!("win-device:{}", id?))
}

pub fn resolve_source(source_id: &str) -> Result<ResolvedSource, CaptureStartError> {
    let _com = ComGuard::enter()?;
    if let Some(endpoint_id) = source_id.strip_prefix("win-device:") {
        let devices = enumerate_output_devices();
        let Some(summary) = devices
            .into_iter()
            .find(|source| source.id == source_id)
        else {
            return Err(CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "The selected output device is no longer available. Choose another source.",
            ));
        };
        if !device_is_active(endpoint_id) {
            return Err(CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "The selected output device is no longer available. Choose another source.",
            ));
        }
        return Ok(ResolvedSource {
            summary,
            platform: PlatformSource::WindowsDevice {
                endpoint_id: endpoint_id.to_string(),
            },
        });
    }
    if let Some(rest) = source_id.strip_prefix("win-process:") {
        let mut parts = rest.splitn(2, ':');
        let pid: u32 = parts
            .next()
            .and_then(|raw| raw.parse().ok())
            .ok_or_else(|| {
                CaptureStartError::new(
                    CaptureErrorKind::SourceUnavailable,
                    "The selected app is no longer available. Choose another source.",
                )
            })?;
        let expected_creation: u64 = parts
            .next()
            .and_then(|raw| raw.parse().ok())
            .ok_or_else(|| {
                CaptureStartError::new(
                    CaptureErrorKind::SourceUnavailable,
                    "The selected app is no longer available. Choose another source.",
                )
            })?;
        let (creation_time, image_path) = process_identity(pid).map_err(|_| {
            CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "The selected app exited or is no longer available. Choose another source.",
            )
        })?;
        if creation_time != expected_creation {
            return Err(CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "The selected app changed identity (the process ID was reused). Choose the app again.",
            ));
        }
        let exe = Path::new(&image_path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Application")
            .to_string();
        let summary = AudioSourceSummary {
            id: source_id.to_string(),
            kind: AudioSourceKind::Process,
            name: exe,
            detail: Some(format!("Process tree · PID {pid}")),
            is_call_app: false,
        };
        return Ok(ResolvedSource {
            summary,
            platform: PlatformSource::WindowsProcess {
                pid,
                creation_time,
                image_path,
            },
        });
    }
    Err(CaptureStartError::new(
        CaptureErrorKind::SourceUnavailable,
        "That audio source is not recognized on Windows.",
    ))
}

pub fn verify_source(source: &ResolvedSource) -> Result<(), String> {
    match &source.platform {
        PlatformSource::WindowsProcess {
            pid,
            creation_time,
            image_path,
        } => {
            let (current_creation, current_path) = process_identity(*pid)
                .map_err(|_| "The selected app exited or is no longer available.".to_string())?;
            if current_creation != *creation_time
                || !current_path.eq_ignore_ascii_case(image_path.as_str())
            {
                return Err(
                    "The selected app changed identity (the process ID was reused). Choose the app again."
                        .to_string(),
                );
            }
            Ok(())
        }
        PlatformSource::WindowsDevice { endpoint_id } => {
            let _com = ComGuard::enter().map_err(|error| error.message)?;
            if device_is_active(endpoint_id) {
                Ok(())
            } else {
                Err("The selected output device is no longer active. Choose another source.".to_string())
            }
        }
        _ => Err("That audio source is not supported on Windows.".to_string()),
    }
}

pub fn start_capture(source: ResolvedSource) -> Result<CaptureSession, CaptureStartError> {
    let control = Arc::new(CaptureControl::new());
    let (event_tx, event_rx) = tokio::sync::mpsc::channel::<CaptureEvent>(32);
    let (raw_tx, raw_rx) = sync_channel::<RawInput>(16);
    let (ready_tx, ready_rx) = sync_channel::<Result<AudioFormat, CaptureStartError>>(1);

    let native_control = control.clone();
    let native_source = source.clone();
    let native_event_tx = event_tx.clone();
    let mut native_handle = Some(
        thread::Builder::new()
            .name("interview-monk-audio".to_string())
            .spawn(move || {
                run_capture_thread(
                    native_source,
                    raw_tx,
                    native_event_tx,
                    native_control,
                    ready_tx,
                );
            })
            .map_err(|_| {
                CaptureStartError::new(
                    CaptureErrorKind::Internal,
                    "The native audio capture worker could not start.",
                )
            })?,
    );

    let format = match ready_rx.recv_timeout(Duration::from_secs(12)) {
        Ok(Ok(format)) => format,
        Ok(Err(error)) => {
            control.signal_stop();
            if let Some(handle) = native_handle.take() {
                let _ = handle.join();
            }
            return Err(error);
        }
        Err(_) => {
            control.signal_stop();
            if let Some(handle) = native_handle.take() {
                let _ = handle.join();
            }
            return Err(CaptureStartError::new(
                CaptureErrorKind::Internal,
                "Audio capture did not start in time.",
            ));
        }
    };

    let processor_event_tx = event_tx;
    let processor_result = thread::Builder::new()
        .name("interview-monk-pcm".to_string())
        .spawn(move || {
            let mut processor = PcmProcessor::new(format.sample_rate, format.channels, format.format);
            let mut chunks = Vec::new();
            loop {
                match raw_rx.recv_timeout(Duration::from_millis(120)) {
                    Ok(RawInput::Audio(data)) => {
                        chunks.clear();
                        processor.push_bytes(&data, &mut chunks);
                        for (pcm, level) in chunks.drain(..) {
                            if processor_event_tx
                                .try_send(CaptureEvent::Chunk { pcm, level })
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Ok(RawInput::Gap) => {
                        if processor_event_tx.try_send(CaptureEvent::Gap).is_err() {
                            return;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
    let processor_handle = match processor_result {
        Ok(handle) => handle,
        Err(_) => {
            control.signal_stop();
            if let Some(handle) = native_handle.take() {
                let _ = handle.join();
            }
            return Err(CaptureStartError::new(
                CaptureErrorKind::Internal,
                "The PCM conversion worker could not start.",
            ));
        }
    };

    let Some(native_handle) = native_handle.take() else {
        control.signal_stop();
        let _ = processor_handle.join();
        return Err(CaptureStartError::new(
            CaptureErrorKind::Internal,
            "The native audio capture worker could not be attached.",
        ));
    };
    control.attach(vec![native_handle, processor_handle]);
    Ok(CaptureSession {
        control,
        events: event_rx,
    })
}

fn run_capture_thread(
    source: ResolvedSource,
    raw_tx: SyncSender<RawInput>,
    event_tx: tokio::sync::mpsc::Sender<CaptureEvent>,
    control: Arc<CaptureControl>,
    ready_tx: SyncSender<Result<AudioFormat, CaptureStartError>>,
) {
    let com = match ComGuard::enter() {
        Ok(guard) => guard,
        Err(error) => {
            let _ = ready_tx.send(Err(error));
            return;
        }
    };
    let opened = match &source.platform {
        PlatformSource::WindowsProcess {
            pid, creation_time, ..
        } => open_process_loopback(*pid, *creation_time, &source),
        PlatformSource::WindowsDevice { endpoint_id } => open_device_loopback(endpoint_id),
        _ => Err(CaptureStartError::new(
            CaptureErrorKind::Unsupported,
            "That audio source is not supported on Windows.",
        )),
    };
    let (client, capture, format) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let _ = ready_tx.send(Err(error));
            return;
        }
    };

    let event_handle = match unsafe { CreateEventW(None, false, false, None) } {
        Ok(handle) => handle,
        Err(_) => {
            let _ = ready_tx.send(Err(CaptureStartError::new(
                CaptureErrorKind::Internal,
                "The audio capture event could not be created.",
            )));
            return;
        }
    };
    if unsafe { client.SetEventHandle(event_handle) }.is_err() {
        unsafe {
            let _ = CloseHandle(event_handle);
        }
        let _ = ready_tx.send(Err(CaptureStartError::new(
            CaptureErrorKind::Internal,
            "The audio capture event could not be attached.",
        )));
        return;
    }
    if unsafe { client.Start() }.is_err() {
        unsafe {
            let _ = CloseHandle(event_handle);
        }
        let _ = ready_tx.send(Err(CaptureStartError::new(
            CaptureErrorKind::Internal,
            "The audio capture stream could not start.",
        )));
        return;
    }

    let _ = ready_tx.send(Ok(AudioFormat {
        sample_rate: format.sample_rate,
        channels: format.channels,
        format: format.format,
        block_align: format.block_align,
    }));

    let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
    let mut last_audio = Instant::now();
    let mut last_health = Instant::now();
    let mut source_lost = false;
    let mut fatal_message: Option<String> = None;

    while !control.is_stopped() {
        let wait = unsafe { WaitForSingleObject(event_handle, 20) };
        if control.is_stopped() {
            break;
        }
        let mut saw_packet = false;
        loop {
            let next = match unsafe { capture.GetNextPacketSize() } {
                Ok(next) => next,
                Err(_) => {
                    fatal_message = Some("The audio capture stream stopped unexpectedly.".to_string());
                    break;
                }
            };
            if next == 0 {
                break;
            }
            let mut data: *mut u8 = ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            if unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }.is_err()
            {
                fatal_message = Some("The audio capture stream stopped unexpectedly.".to_string());
                break;
            }
            if frames > 0 {
                saw_packet = true;
                let byte_count = frames as usize * format.block_align as usize;
                let packet = if flags & silent_flag != 0 || data.is_null() {
                    vec![0u8; byte_count]
                } else {
                    unsafe { std::slice::from_raw_parts(data, byte_count) }.to_vec()
                };
                match raw_tx.try_send(RawInput::Audio(packet)) {
                    Ok(()) => {}
                    Err(std::sync::mpsc::TrySendError::Full(_)) => {
                        let _ = raw_tx.try_send(RawInput::Gap);
                    }
                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                        fatal_message = Some("The audio processing worker stopped.".to_string());
                        break;
                    }
                }
            }
            if unsafe { capture.ReleaseBuffer(frames) }.is_err() {
                fatal_message = Some("The audio capture stream stopped unexpectedly.".to_string());
                break;
            }
        }
        if fatal_message.is_some() {
            break;
        }
        if saw_packet {
            last_audio = Instant::now();
        }
        if wait == WAIT_TIMEOUT || !saw_packet {
            if last_health.elapsed() >= Duration::from_millis(100) {
                last_health = Instant::now();
                if let Err(message) = verify_source(&source) {
                    let _ = event_tx.try_send(CaptureEvent::SourceLost { message });
                    source_lost = true;
                    break;
                }
            }
            let frame_period = Duration::from_millis(20);
            while last_audio.elapsed() >= frame_period && !control.is_stopped() {
                if last_health.elapsed() >= Duration::from_millis(200) {
                    last_health = Instant::now();
                    if let Err(message) = verify_source(&source) {
                        let _ = event_tx.try_send(CaptureEvent::SourceLost { message });
                        source_lost = true;
                        break;
                    }
                }
                let frames = (format.sample_rate / 50).max(1) as usize;
                let silence = vec![0u8; frames * format.block_align as usize];
                let _ = raw_tx.try_send(RawInput::Audio(silence));
                last_audio += frame_period;
            }
            if source_lost {
                break;
            }
        }
        if wait == WAIT_OBJECT_0 && !saw_packet {
            // Keep the loop responsive without manufacturing audio on an
            // active stream until a short silence interval has passed.
        }
    }

    let _ = unsafe { client.Stop() };
    drop(capture);
    drop(client);
    unsafe {
        let _ = CloseHandle(event_handle);
    }
    if let Some(message) = fatal_message {
        let _ = event_tx.try_send(CaptureEvent::Fatal { message });
    }
    drop(com);
}

fn open_process_loopback(
    pid: u32,
    expected_creation: u64,
    source: &ResolvedSource,
) -> Result<(IAudioClient, IAudioCaptureClient, AudioFormat), CaptureStartError> {
    let PlatformSource::WindowsProcess {
        creation_time,
        image_path,
        ..
    } = &source.platform
    else {
        return Err(CaptureStartError::new(
            CaptureErrorKind::Unsupported,
            "That audio source is not supported on Windows.",
        ));
    };
    let (current_creation, current_path) = process_identity(pid).map_err(|_| {
        CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The selected app exited or is no longer available. Choose another source.",
        )
    })?;
    if current_creation != expected_creation
        || current_creation != *creation_time
        || !current_path.eq_ignore_ascii_case(image_path.as_str())
    {
        return Err(CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The selected app changed identity (the process ID was reused). Choose the app again.",
        ));
    }

    let mut activation_params = AUDIOCLIENT_ACTIVATION_PARAMS::default();
    unsafe {
        activation_params.ActivationType = AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
        activation_params.Anonymous.ProcessLoopbackParams = AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
            TargetProcessId: pid,
            ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
        };
    }
    let mut prop_variant = PROPVARIANT::default();
    unsafe {
        let anonymous = ManuallyDrop::new(windows::Win32::System::Com::StructuredStorage::PROPVARIANT_0_0 {
            vt: VT_BLOB,
            wReserved1: 0,
            wReserved2: 0,
            wReserved3: 0,
            Anonymous: windows::Win32::System::Com::StructuredStorage::PROPVARIANT_0_0_0 {
                blob: BLOB {
                    cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                    pBlobData: (&mut activation_params as *mut AUDIOCLIENT_ACTIVATION_PARAMS) as *mut u8,
                },
            },
        });
        prop_variant.Anonymous = windows::Win32::System::Com::StructuredStorage::PROPVARIANT_0 {
            Anonymous: anonymous,
        };
    }

    let event = unsafe { CreateEventW(None, false, false, None) }.map_err(|_| {
        CaptureStartError::new(
            CaptureErrorKind::Internal,
            "The audio activation event could not be created.",
        )
    })?;
    let outcome: Arc<Mutex<Option<Result<ActivationOutcome, i32>>>> = Arc::new(Mutex::new(None));
    let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler {
        event: event.0 as isize,
        outcome: outcome.clone(),
    }
    .into();
    let async_operation = match unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &<IAudioClient as Interface>::IID,
            Some(&prop_variant as *const PROPVARIANT),
            &handler,
        )
    } {
        Ok(operation) => operation,
        Err(error) => {
            unsafe {
                let _ = CloseHandle(event);
            }
            let kind = if error.code().0 == windows::Win32::Foundation::E_ACCESSDENIED.0 {
                CaptureErrorKind::PermissionDenied
            } else {
                CaptureErrorKind::SourceUnavailable
            };
            return Err(CaptureStartError::new(
                kind,
                "Per-app audio capture could not start for the selected app.",
            ));
        }
    };
    let _ = unsafe { WaitForSingleObject(event, 12_000) };
    let result = {
        let mut guard = outcome
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.take()
    };
    drop(async_operation);
    drop(handler);
    unsafe {
        let _ = CloseHandle(event);
    }
    let result = result.ok_or_else(|| {
        CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "Per-app audio capture did not activate in time.",
        )
    })?;
    let interface = match result {
        Ok(ActivationOutcome(Some(interface))) => interface,
        Ok(ActivationOutcome(None)) => {
            return Err(CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "Per-app audio capture did not return an audio stream.",
            ))
        }
        Err(code) => {
            let kind = if code == windows::Win32::Foundation::E_ACCESSDENIED.0 {
                CaptureErrorKind::PermissionDenied
            } else {
                CaptureErrorKind::SourceUnavailable
            };
            return Err(CaptureStartError::new(
                kind,
                if kind == CaptureErrorKind::PermissionDenied {
                    "Windows denied per-app audio capture for the selected app."
                } else {
                    "Per-app audio capture could not start for the selected app. Choose an output device or another app."
                },
            ));
        }
    };
    let client: IAudioClient = interface.cast().map_err(|_| {
        CaptureStartError::new(
            CaptureErrorKind::Internal,
            "The activated audio stream was not an audio client.",
        )
    })?;
    let format = AudioFormat {
        sample_rate: PROCESS_LOOPBACK_FORMAT_RATE,
        channels: PROCESS_LOOPBACK_CHANNELS,
        format: SampleFormat::I16,
        block_align: PROCESS_LOOPBACK_CHANNELS * 2,
    };
    let wave_format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: PROCESS_LOOPBACK_CHANNELS,
        nSamplesPerSec: PROCESS_LOOPBACK_FORMAT_RATE,
        nAvgBytesPerSec: PROCESS_LOOPBACK_FORMAT_RATE * format.block_align as u32,
        nBlockAlign: format.block_align,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    unsafe {
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                0,
                0,
                &wave_format as *const WAVEFORMATEX,
                None,
            )
            .map_err(|_| {
                CaptureStartError::new(
                    CaptureErrorKind::SourceUnavailable,
                    "Per-app audio capture could not be initialized for the selected app.",
                )
            })?;
    }
    let capture: IAudioCaptureClient = unsafe { client.GetService::<IAudioCaptureClient>() }
        .map_err(|_| {
            CaptureStartError::new(
                CaptureErrorKind::Internal,
                "The audio capture service could not be obtained.",
            )
        })?;
    Ok((client, capture, format))
}

fn open_device_loopback(
    endpoint_id: &str,
) -> Result<(IAudioClient, IAudioCaptureClient, AudioFormat), CaptureStartError> {
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(
            &MMDeviceEnumerator,
            None::<&windows::core::IUnknown>,
            CLSCTX_ALL,
        )
    }
    .map_err(|_| {
        CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The Windows audio device service is unavailable.",
        )
    })?;
    let wide: Vec<u16> = endpoint_id.encode_utf16().chain(std::iter::once(0)).collect();
    let device = unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }.map_err(|_| {
        CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The selected output device is no longer available. Choose another source.",
        )
    })?;
    let state = unsafe { device.GetState() }.unwrap_or(DEVICE_STATE_ACTIVE);
    if state != DEVICE_STATE_ACTIVE {
        return Err(CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The selected output device is no longer active. Choose another source.",
        ));
    }
    let client: IAudioClient = unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }.map_err(|_| {
        CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The selected output device could not be opened for loopback capture.",
        )
    })?;
    let mix_pointer = unsafe { client.GetMixFormat() }.map_err(|_| {
        CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The selected output device format could not be read.",
        )
    })?;
    if mix_pointer.is_null() {
        return Err(CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The selected output device format could not be read.",
        ));
    }
    let wave = unsafe { ptr::read_unaligned(mix_pointer) };
    let channels = wave.nChannels;
    let sample_rate = wave.nSamplesPerSec;
    let block_align = wave.nBlockAlign;
    let bits = wave.wBitsPerSample;
    let tag = wave.wFormatTag;
    let mut subformat = None;
    if tag == 0xFFFE && wave.cbSize >= 22 {
        let ext_pointer = mix_pointer as *const WAVEFORMATEXTENSIBLE;
        subformat = Some(unsafe {
            ptr::read_unaligned(ptr::addr_of!((*ext_pointer).SubFormat))
        });
    }
    let format = if tag == WAVE_FORMAT_IEEE_FLOAT as u16
        || subformat == Some(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)
    {
        if bits != 32 {
            unsafe { CoTaskMemFree(Some(mix_pointer as *const _)) };
            return Err(CaptureStartError::new(
                CaptureErrorKind::Unsupported,
                "The selected output device uses an unsupported audio sample format.",
            ));
        }
        SampleFormat::F32
    } else if tag == WAVE_FORMAT_PCM as u16 || subformat == Some(KSDATAFORMAT_SUBTYPE_PCM) {
        match bits {
            16 => SampleFormat::I16,
            24 => SampleFormat::I24,
            32 => SampleFormat::I32,
            _ => {
                unsafe { CoTaskMemFree(Some(mix_pointer as *const _)) };
                return Err(CaptureStartError::new(
                    CaptureErrorKind::Unsupported,
                    "The selected output device uses an unsupported audio bit depth.",
                ));
            }
        }
    } else {
        unsafe { CoTaskMemFree(Some(mix_pointer as *const _)) };
        return Err(CaptureStartError::new(
            CaptureErrorKind::Unsupported,
            "The selected output device uses an unsupported audio format.",
        ));
    };
    if channels == 0 || sample_rate == 0 || block_align == 0 {
        unsafe { CoTaskMemFree(Some(mix_pointer as *const _)) };
        return Err(CaptureStartError::new(
            CaptureErrorKind::Unsupported,
            "The selected output device reported an invalid audio format.",
        ));
    }
    let init_result = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            0,
            0,
            mix_pointer as *const WAVEFORMATEX,
            None,
        )
    };
    unsafe {
        CoTaskMemFree(Some(mix_pointer as *const _));
    }
    init_result.map_err(|_| {
        CaptureStartError::new(
            CaptureErrorKind::SourceUnavailable,
            "The selected output device could not be initialized for loopback capture.",
        )
    })?;
    let capture: IAudioCaptureClient = unsafe { client.GetService::<IAudioCaptureClient>() }
        .map_err(|_| {
            CaptureStartError::new(
                CaptureErrorKind::Internal,
                "The audio capture service could not be obtained.",
            )
        })?;
    Ok((
        client,
        capture,
        AudioFormat {
            sample_rate,
            channels,
            format,
            block_align,
        },
    ))
}
