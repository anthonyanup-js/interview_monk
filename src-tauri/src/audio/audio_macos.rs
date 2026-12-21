use std::ffi::{c_char, c_int, c_void, CStr};
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::{
    AudioSourceCatalog, AudioSourceKind, AudioSourceSummary, CaptureControl, CaptureErrorKind,
    CaptureEvent, CaptureSession, CaptureStartError, PcmProcessor, PlatformSource, ResolvedSource,
    SampleFormat,
};

#[repr(C)]
struct ImMacTapCapture {
    _private: [u8; 0],
}

type AppCallback = extern "C" fn(
    pid: i32,
    name: *const c_char,
    bundle_id: *const c_char,
    path: *const c_char,
    start_sec: u64,
    start_usec: u64,
    context: *mut c_void,
);
type DeviceCallback =
    extern "C" fn(uid: *const c_char, name: *const c_char, is_default: c_int, context: *mut c_void);

unsafe extern "C" {
    fn im_macos_tap_supported() -> c_int;
    fn im_macos_default_output_uid(buffer: *mut c_char, length: usize) -> c_int;
    fn im_macos_device_exists(uid: *const c_char) -> c_int;
    fn im_macos_process_identity(
        pid: i32,
        path: *mut c_char,
        path_length: usize,
        start_sec: *mut u64,
        start_usec: *mut u64,
    ) -> c_int;
    fn im_macos_list_apps(callback: AppCallback, context: *mut c_void);
    fn im_macos_list_devices(callback: DeviceCallback, context: *mut c_void);
    fn im_macos_tap_start(
        pid: i32,
        device_uid: *const c_char,
        out_sample_rate: *mut f64,
        error_buffer: *mut c_char,
        error_length: usize,
    ) -> *mut ImMacTapCapture;
    fn im_macos_tap_stop(capture: *mut ImMacTapCapture);
    fn im_macos_tap_read(
        capture: *mut ImMacTapCapture,
        out: *mut f32,
        max_samples: usize,
    ) -> usize;
    fn im_macos_tap_take_dropped(capture: *mut ImMacTapCapture) -> u64;
}

fn c_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn default_output_uid() -> Option<String> {
    let mut buffer = [0 as c_char; 512];
    if unsafe { im_macos_default_output_uid(buffer.as_mut_ptr(), buffer.len()) } == 0 {
        return None;
    }
    Some(c_string(buffer.as_ptr()))
}

fn process_identity(pid: i32) -> Option<(String, u64, u64)> {
    let mut path_buffer = [0 as c_char; 4096];
    let mut start_sec = 0u64;
    let mut start_usec = 0u64;
    let ok = unsafe {
        im_macos_process_identity(
            pid,
            path_buffer.as_mut_ptr(),
            path_buffer.len(),
            &mut start_sec,
            &mut start_usec,
        )
    };
    if ok == 0 {
        return None;
    }
    Some((c_string(path_buffer.as_ptr()), start_sec, start_usec))
}

fn device_exists(uid: &str) -> bool {
    let Ok(value) = std::ffi::CString::new(uid) else {
        return false;
    };
    unsafe { im_macos_device_exists(value.as_ptr()) != 0 }
}

extern "C" fn collect_app(
    pid: i32,
    name: *const c_char,
    bundle_id: *const c_char,
    path: *const c_char,
    start_sec: u64,
    start_usec: u64,
    context: *mut c_void,
) {
    let list = unsafe { &mut *(context as *mut Vec<AudioSourceSummary>) };
    let app_name = c_string(name);
    let bundle = c_string(bundle_id);
    let executable = c_string(path);
    let lower = format!("{} {}", app_name, bundle).to_lowercase();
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
    let detail = if bundle.is_empty() {
        Path::new(&executable)
            .file_name()
            .and_then(|value| value.to_str())
            .map(|value| value.to_string())
    } else {
        Some(bundle)
    };
    list.push(AudioSourceSummary {
        id: format!("mac-process:{pid}:{start_sec}.{start_usec}"),
        kind: AudioSourceKind::Process,
        name: app_name,
        detail,
        is_call_app,
    });
}

extern "C" fn collect_device(
    uid: *const c_char,
    name: *const c_char,
    is_default: c_int,
    context: *mut c_void,
) {
    let list = unsafe { &mut *(context as *mut Vec<AudioSourceSummary>) };
    let device_uid = c_string(uid);
    if device_uid.is_empty() {
        return;
    }
    let device_name = c_string(name);
    list.push(AudioSourceSummary {
        id: format!("mac-output:{device_uid}"),
        kind: AudioSourceKind::OutputDevice,
        name: device_name,
        detail: Some(if is_default != 0 {
            "Default output device · Core Audio process tap".to_string()
        } else {
            "Output device · Core Audio process tap".to_string()
        }),
        is_call_app: false,
    });
}

pub fn list_sources() -> AudioSourceCatalog {
    let supported = unsafe { im_macos_tap_supported() != 0 };
    let mut apps = Vec::new();
    let mut devices = Vec::new();
    if supported {
        unsafe {
            im_macos_list_apps(collect_app, (&mut apps as *mut Vec<AudioSourceSummary>) as *mut c_void);
            im_macos_list_devices(
                collect_device,
                (&mut devices as *mut Vec<AudioSourceSummary>) as *mut c_void,
            );
        }
    }
    apps.sort_by(|left, right| {
        right
            .is_call_app
            .cmp(&left.is_call_app)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    let reason = if supported {
        None
    } else {
        Some(
            "Core Audio process taps require macOS 14.2 or later on this Mac. System audio capture is unavailable."
                .to_string(),
        )
    };
    AudioSourceCatalog {
        platform: "macos",
        process_capture_supported: supported,
        process_capture_reason: reason.clone(),
        output_capture_supported: supported,
        output_capture_reason: reason,
        apps,
        devices,
    }
}

pub fn default_output_source_id() -> Result<String, CaptureStartError> {
    default_output_uid().map(|uid| format!("mac-output:{uid}")).ok_or_else(|| {
        CaptureStartError::new(CaptureErrorKind::SourceUnavailable, "No default speaker is available.")
    })
}

pub fn resolve_source(source_id: &str) -> Result<ResolvedSource, CaptureStartError> {
    if unsafe { im_macos_tap_supported() == 0 } {
        return Err(CaptureStartError::new(
            CaptureErrorKind::Unsupported,
            "Core Audio process taps require macOS 14.2 or later on this Mac.",
        ));
    }
    if let Some(uid) = source_id.strip_prefix("mac-output:") {
        if !device_exists(uid) {
            return Err(CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "The selected output device is no longer available. Choose another source.",
            ));
        }
        let default_uid = default_output_uid().ok_or_else(|| {
            CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "No active output device is available for system audio capture.",
            )
        })?;
        let mut devices = Vec::new();
        unsafe {
            im_macos_list_devices(
                collect_device,
                (&mut devices as *mut Vec<AudioSourceSummary>) as *mut c_void,
            );
        }
        let summary = devices
            .into_iter()
            .find(|source| source.id == source_id)
            .unwrap_or_else(|| AudioSourceSummary {
                id: source_id.to_string(),
                kind: AudioSourceKind::OutputDevice,
                name: "Output device".to_string(),
                detail: Some("Core Audio process tap".to_string()),
                is_call_app: false,
            });
        return Ok(ResolvedSource {
            summary,
            platform: PlatformSource::MacOutputDevice {
                device_uid: uid.to_string(),
                default_output_uid: default_uid,
            },
        });
    }
    if let Some(rest) = source_id.strip_prefix("mac-process:") {
        let mut parts = rest.splitn(2, ':');
        let pid: i32 = parts
            .next()
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| {
                CaptureStartError::new(
                    CaptureErrorKind::SourceUnavailable,
                    "The selected app is no longer available. Choose another source.",
                )
            })?;
        let expected = parts.next().unwrap_or_default();
        let mut split = expected.splitn(2, '.');
        let expected_sec: u64 = split.next().and_then(|value| value.parse().ok()).unwrap_or(0);
        let expected_usec: u64 = split.next().and_then(|value| value.parse().ok()).unwrap_or(0);
        let (executable, start_sec, start_usec) = process_identity(pid).ok_or_else(|| {
            CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "The selected app exited or is no longer available. Choose another source.",
            )
        })?;
        if start_sec != expected_sec || start_usec != expected_usec {
            return Err(CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "The selected app changed identity (the process ID was reused). Choose the app again.",
            ));
        }
        let default_uid = default_output_uid().ok_or_else(|| {
            CaptureStartError::new(
                CaptureErrorKind::SourceUnavailable,
                "No active output device is available for system audio capture.",
            )
        })?;
        let name = Path::new(&executable)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("Application")
            .to_string();
        return Ok(ResolvedSource {
            summary: AudioSourceSummary {
                id: source_id.to_string(),
                kind: AudioSourceKind::Process,
                name,
                detail: Some(format!("Process · PID {pid}")),
                is_call_app: false,
            },
            platform: PlatformSource::MacProcess {
                pid,
                start_sec,
                start_usec,
                executable,
                default_output_uid: default_uid,
            },
        });
    }
    Err(CaptureStartError::new(
        CaptureErrorKind::SourceUnavailable,
        "That audio source is not recognized on macOS.",
    ))
}

pub fn verify_source(source: &ResolvedSource) -> Result<(), String> {
    let current_default = default_output_uid();
    match &source.platform {
        PlatformSource::MacProcess {
            pid,
            start_sec,
            start_usec,
            executable,
            default_output_uid,
        } => {
            let (current_path, current_sec, current_usec) = process_identity(*pid)
                .ok_or_else(|| "The selected app exited or is no longer available.".to_string())?;
            if current_sec != *start_sec
                || current_usec != *start_usec
                || !current_path.eq_ignore_ascii_case(executable.as_str())
            {
                return Err(
                    "The selected app changed identity (the process ID was reused). Choose the app again."
                        .to_string(),
                );
            }
            if current_default.as_deref() != Some(default_output_uid.as_str()) {
                return Err(
                    "The output device changed; system audio would come from a different device. Choose an audio source again."
                        .to_string(),
                );
            }
            Ok(())
        }
        PlatformSource::MacOutputDevice {
            device_uid,
            default_output_uid,
        } => {
            if current_default.as_deref() != Some(default_output_uid.as_str()) {
                return Err(
                    "The output device changed; system audio would come from a different device. Choose an audio source again."
                        .to_string(),
                );
            }
            if !device_exists(device_uid) {
                return Err(
                    "The selected output device is no longer available. Choose another source."
                        .to_string(),
                );
            }
            Ok(())
        }
        _ => Err("That audio source is not supported on macOS.".to_string()),
    }
}

pub fn start_capture(source: ResolvedSource) -> Result<CaptureSession, CaptureStartError> {
    let control = Arc::new(CaptureControl::new());
    let (event_tx, event_rx) = tokio::sync::mpsc::channel::<CaptureEvent>(32);
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<f64, CaptureStartError>>(1);
    let worker_control = control.clone();
    let worker_source = source.clone();
    let handle = thread::Builder::new()
        .name("interview-monk-audio".to_string())
        .spawn(move || {
            run_macos_capture(worker_source, event_tx, worker_control, ready_tx);
        })
        .map_err(|_| {
            CaptureStartError::new(
                CaptureErrorKind::Internal,
                "The native audio capture worker could not start.",
            )
        })?;

    match ready_rx.recv_timeout(Duration::from_secs(25)) {
        Ok(Ok(_sample_rate)) => {
            control.attach(vec![handle]);
            Ok(CaptureSession {
                control,
                events: event_rx,
            })
        }
        Ok(Err(error)) => {
            control.signal_stop();
            let _ = handle.join();
            Err(error)
        }
        Err(_) => {
            control.signal_stop();
            drop(handle);
            Err(CaptureStartError::new(
                CaptureErrorKind::Internal,
                "Audio capture did not start in time.",
            ))
        }
    }
}

fn run_macos_capture(
    source: ResolvedSource,
    event_tx: tokio::sync::mpsc::Sender<CaptureEvent>,
    control: Arc<CaptureControl>,
    ready_tx: std::sync::mpsc::SyncSender<Result<f64, CaptureStartError>>,
) {
    let (pid, device_uid) = match &source.platform {
        PlatformSource::MacProcess { pid, .. } => (*pid, None),
        PlatformSource::MacOutputDevice { device_uid, .. } => (0, Some(device_uid.clone())),
        _ => {
            let _ = ready_tx.send(Err(CaptureStartError::new(
                CaptureErrorKind::Unsupported,
                "That audio source is not supported on macOS.",
            )));
            return;
        }
    };
    let mut error_buffer = [0 as c_char; 512];
    let device_c = device_uid
        .as_deref()
        .and_then(|uid| std::ffi::CString::new(uid).ok());
    let device_ptr = device_c
        .as_ref()
        .map(|value| value.as_ptr())
        .unwrap_or(ptr::null());
    let mut sample_rate = 0.0f64;
    let capture = unsafe {
        im_macos_tap_start(
            pid,
            device_ptr,
            &mut sample_rate,
            error_buffer.as_mut_ptr(),
            error_buffer.len(),
        )
    };
    if capture.is_null() {
        let message = c_string(error_buffer.as_ptr());
        let kind = if message.to_lowercase().contains("permission") {
            CaptureErrorKind::PermissionDenied
        } else if message.to_lowercase().contains("macos 14.2") {
            CaptureErrorKind::Unsupported
        } else {
            CaptureErrorKind::SourceUnavailable
        };
        let _ = ready_tx.send(Err(CaptureStartError::new(kind, message)));
        return;
    }
    let sample_rate = if sample_rate > 0.0 {
        sample_rate
    } else {
        48_000.0
    };
    let _ = ready_tx.send(Ok(sample_rate));

    let mut processor = PcmProcessor::new(sample_rate.round() as u32, 1, SampleFormat::F32);
    let mut chunks = Vec::new();
    let mut samples = vec![0.0f32; 4_096];
    let mut last_audio = Instant::now();
    let mut last_health = Instant::now();
    let frame_period = Duration::from_millis(20);
    let silence_frames = ((sample_rate / 50.0).round() as usize).max(1);
    while !control.is_stopped() {
        let count = unsafe {
            im_macos_tap_read(capture, samples.as_mut_ptr(), samples.len())
        };
        let dropped = unsafe { im_macos_tap_take_dropped(capture) };
        if dropped > 0 {
            if event_tx.try_send(CaptureEvent::Gap).is_err() {
                break;
            }
        }
        if count > 0 {
            last_audio = Instant::now();
            chunks.clear();
            processor.push_f32_samples(&samples[..count], &mut chunks);
            let mut send_failed = false;
            for (pcm, level) in chunks.drain(..) {
                if event_tx
                    .try_send(CaptureEvent::Chunk { pcm, level })
                    .is_err()
                {
                    send_failed = true;
                    break;
                }
            }
            if send_failed {
                break;
            }
            continue;
        }
        if last_health.elapsed() >= Duration::from_millis(100) {
            last_health = Instant::now();
            if let Err(message) = verify_source(&source) {
                let _ = event_tx.try_send(CaptureEvent::SourceLost { message });
                break;
            }
        }
        let mut send_failed = false;
        while last_audio.elapsed() >= frame_period && !control.is_stopped() {
            last_audio += frame_period;
            chunks.clear();
            processor.push_silence_frames(silence_frames, &mut chunks);
            for (pcm, level) in chunks.drain(..) {
                if event_tx
                    .try_send(CaptureEvent::Chunk { pcm, level })
                    .is_err()
                {
                    send_failed = true;
                    break;
                }
            }
            if send_failed {
                break;
            }
        }
        if send_failed {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    unsafe {
        im_macos_tap_stop(capture);
    }
}
