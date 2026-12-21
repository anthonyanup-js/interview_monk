use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use serde::Serialize;
use tokio::sync::mpsc;

#[cfg(target_os = "macos")]
mod audio_macos;
#[cfg(target_os = "windows")]
mod audio_windows;
#[cfg(any(target_os = "windows", target_os = "macos"))]
mod audio_microphone;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
pub const CHUNK_BYTES: usize = 2_560;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSourceKind {
    Process,
    OutputDevice,
    Microphone,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AudioSourceSummary {
    pub id: String,
    pub kind: AudioSourceKind,
    pub name: String,
    pub detail: Option<String>,
    pub is_call_app: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSourceCatalog {
    pub platform: &'static str,
    pub process_capture_supported: bool,
    pub process_capture_reason: Option<String>,
    pub output_capture_supported: bool,
    pub output_capture_reason: Option<String>,
    pub apps: Vec<AudioSourceSummary>,
    pub devices: Vec<AudioSourceSummary>,
}

#[derive(Clone, Debug)]
pub enum PlatformSource {
    Microphone,
    WindowsProcess {
        pid: u32,
        creation_time: u64,
        image_path: String,
    },
    WindowsDevice {
        endpoint_id: String,
    },
    MacProcess {
        pid: i32,
        start_sec: u64,
        start_usec: u64,
        executable: String,
        default_output_uid: String,
    },
    MacOutputDevice {
        device_uid: String,
        default_output_uid: String,
    },
    Unsupported,
}

#[derive(Clone, Debug)]
pub struct ResolvedSource {
    pub summary: AudioSourceSummary,
    pub platform: PlatformSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureErrorKind {
    Unsupported,
    PermissionDenied,
    SourceUnavailable,
    Internal,
}

#[derive(Clone, Debug)]
pub struct CaptureStartError {
    pub kind: CaptureErrorKind,
    pub message: String,
}

impl CaptureStartError {
    pub fn new(kind: CaptureErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

#[derive(Debug)]
pub enum CaptureEvent {
    Chunk { pcm: Vec<u8>, level: f32 },
    Gap,
    SourceLost { message: String },
    Fatal { message: String },
}

struct JoinState {
    handles: Option<Vec<JoinHandle<()>>>,
    done: bool,
}

pub struct CaptureControl {
    stop: AtomicBool,
    join: Mutex<JoinState>,
    join_done: Condvar,
}

impl CaptureControl {
    fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            join: Mutex::new(JoinState {
                handles: None,
                done: false,
            }),
            join_done: Condvar::new(),
        }
    }

    fn attach(&self, handles: Vec<JoinHandle<()>>) {
        let mut state = self
            .join
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.handles = Some(handles);
        if self.stop.load(Ordering::SeqCst) {
            // The stop request raced with thread creation; the threads will observe it.
        }
    }

    pub fn signal_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Stops and joins the native capture and processing threads. Safe to call
    /// more than once and from either the command or the listening task; every
    /// caller waits until the source has been released.
    pub fn stop_and_join(&self) {
        self.signal_stop();
        let handles = {
            let mut state = self
                .join
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if let Some(handles) = state.handles.take() {
                    state.done = false;
                    break handles;
                }
                if state.done {
                    return;
                }
                state = self
                    .join_done
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        for handle in handles {
            let _ = handle.join();
        }
        let mut state = self
            .join
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.done = true;
        self.join_done.notify_all();
    }
}

pub struct CaptureSession {
    pub control: Arc<CaptureControl>,
    pub events: mpsc::Receiver<CaptureEvent>,
}

impl CaptureSession {
    fn from_parts(
        control: Arc<CaptureControl>,
        handles: Vec<JoinHandle<()>>,
        events: mpsc::Receiver<CaptureEvent>,
    ) -> Self {
        control.attach(handles);
        Self { control, events }
    }
}

#[cfg(target_os = "windows")]
pub use audio_windows::list_sources;
#[cfg(target_os = "windows")]
use audio_windows as platform_audio;

#[cfg(target_os = "macos")]
pub use audio_macos::list_sources;
#[cfg(target_os = "macos")]
use audio_macos as platform_audio;

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn list_sources() -> AudioSourceCatalog {
    AudioSourceCatalog {
        platform: "other",
        process_capture_supported: false,
        process_capture_reason: Some(
            "System audio capture is not available on this platform.".to_string(),
        ),
        output_capture_supported: false,
        output_capture_reason: Some(
            "System audio capture is not available on this platform.".to_string(),
        ),
        apps: Vec::new(),
        devices: Vec::new(),
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn resolve_source(source_id: &str) -> Result<ResolvedSource, CaptureStartError> {
    if source_id == "microphone" {
        audio_microphone::verify()?;
        return Ok(ResolvedSource {
            summary: AudioSourceSummary {
                id: source_id.to_string(), kind: AudioSourceKind::Microphone,
                name: "Microphone".to_string(), detail: Some("Default microphone".to_string()),
                is_call_app: false,
            },
            platform: PlatformSource::Microphone,
        });
    }
    if source_id == "speaker" {
        let id = platform_audio::default_output_source_id()?;
        let mut resolved = platform_audio::resolve_source(&id)?;
        resolved.summary.id = source_id.to_string();
        resolved.summary.name = "Speaker".to_string();
        return Ok(resolved);
    }
    platform_audio::resolve_source(source_id)
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn verify_source(source: &ResolvedSource) -> Result<(), String> {
    if matches!(source.platform, PlatformSource::Microphone) {
        return audio_microphone::verify().map_err(|error| error.message);
    }
    platform_audio::verify_source(source)
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn start_capture(source: ResolvedSource) -> Result<CaptureSession, CaptureStartError> {
    if matches!(source.platform, PlatformSource::Microphone) {
        return audio_microphone::start_capture();
    }
    platform_audio::start_capture(source)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn resolve_source(_source_id: &str) -> Result<ResolvedSource, CaptureStartError> {
    Err(CaptureStartError::new(
        CaptureErrorKind::Unsupported,
        "System audio capture is not available on this platform.",
    ))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn verify_source(_source: &ResolvedSource) -> Result<(), String> {
    Err("System audio capture is not available on this platform.".to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn start_capture(_source: ResolvedSource) -> Result<CaptureSession, CaptureStartError> {
    Err(CaptureStartError::new(
        CaptureErrorKind::Unsupported,
        "System audio capture is not available on this platform.",
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    F32,
    I16,
    I24,
    I32,
}

impl SampleFormat {
    pub fn bytes_per_sample(self) -> usize {
        match self {
            Self::F32 | Self::I32 => 4,
            Self::I24 => 3,
            Self::I16 => 2,
        }
    }
}

/// Bounded buffering happens in the platform capture worker. This processor
/// downmixes and resamples chunks on its own thread into exact 80 ms, mono,
/// 16 kHz signed 16-bit little-endian PCM frames.
pub struct PcmProcessor {
    sample_rate: u32,
    channels: u16,
    format: SampleFormat,
    carry: Vec<f32>,
    next_pos: f64,
    out_pcm: Vec<u8>,
    level_sum_sq: f64,
    level_count: usize,
}

impl PcmProcessor {
    pub fn new(sample_rate: u32, channels: u16, format: SampleFormat) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            format,
            carry: Vec::new(),
            next_pos: 0.0,
            out_pcm: Vec::with_capacity(CHUNK_BYTES * 2),
            level_sum_sq: 0.0,
            level_count: 0,
        }
    }

    pub fn push_bytes(&mut self, data: &[u8], out: &mut Vec<(Vec<u8>, f32)>) {
        let bytes_per_sample = self.format.bytes_per_sample();
        let frame_bytes = bytes_per_sample * self.channels as usize;
        if frame_bytes == 0 || data.len() < frame_bytes {
            return;
        }
        let frames = data.len() / frame_bytes;
        let mut mono = Vec::with_capacity(frames);
        for frame in 0..frames {
            let base = frame * frame_bytes;
            let mut sum = 0.0f32;
            for channel in 0..self.channels as usize {
                let offset = base + channel * bytes_per_sample;
                let Some(slice) = data.get(offset..offset + bytes_per_sample) else {
                    continue;
                };
                sum += decode_sample(self.format, slice);
            }
            mono.push(sum / self.channels as f32);
        }
        self.push_mono(&mono, out);
    }

    pub fn push_silence_frames(&mut self, input_frames: usize, out: &mut Vec<(Vec<u8>, f32)>) {
        if input_frames == 0 {
            return;
        }
        let silence = vec![0.0f32; input_frames];
        self.push_mono(&silence, out);
    }

    pub fn push_f32_samples(&mut self, samples: &[f32], out: &mut Vec<(Vec<u8>, f32)>) {
        let cleaned: Vec<f32> = samples
            .iter()
            .map(|sample| {
                if sample.is_finite() {
                    sample.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            })
            .collect();
        self.push_mono(&cleaned, out);
    }

    fn push_mono(&mut self, samples: &[f32], out: &mut Vec<(Vec<u8>, f32)>) {
        if samples.is_empty() {
            return;
        }
        self.carry.extend_from_slice(samples);
        let step = self.sample_rate as f64 / TARGET_SAMPLE_RATE as f64;
        while self.next_pos + 1.0 < self.carry.len() as f64 {
            let base_index = self.next_pos.floor() as usize;
            let fraction = (self.next_pos - base_index as f64) as f32;
            let first = self.carry[base_index];
            let second = self.carry[base_index + 1];
            let value = first + (second - first) * fraction;
            let clamped = value.clamp(-1.0, 1.0);
            let pcm = (clamped * 32767.0).round() as i16;
            self.level_sum_sq += (clamped as f64) * (clamped as f64);
            self.level_count += 1;
            self.out_pcm.extend_from_slice(&pcm.to_le_bytes());
            if self.out_pcm.len() >= CHUNK_BYTES {
                let chunk: Vec<u8> = self.out_pcm.drain(..CHUNK_BYTES).collect();
                let rms = if self.level_count > 0 {
                    (self.level_sum_sq / self.level_count as f64).sqrt()
                } else {
                    0.0
                };
                let level = normalize_level(rms as f32);
                self.level_sum_sq = 0.0;
                self.level_count = 0;
                out.push((chunk, level));
            }
            self.next_pos += step;
        }
        let drop_count = self.next_pos.floor() as usize;
        if drop_count > 0 {
            let drop_count = drop_count.min(self.carry.len().saturating_sub(1));
            if drop_count > 0 {
                self.carry.drain(..drop_count);
                self.next_pos -= drop_count as f64;
            }
        }
        if self.carry.len() > 4_096 {
            // Keep memory bounded if a malformed input stops consuming.
            let keep_from = self.carry.len().saturating_sub(2);
            self.carry.drain(..keep_from);
            self.next_pos = self.next_pos.min(1.0);
        }
    }
}

fn decode_sample(format: SampleFormat, bytes: &[u8]) -> f32 {
    match format {
        SampleFormat::F32 => {
            let arr: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
            f32::from_le_bytes(arr).clamp(-1.0, 1.0)
        }
        SampleFormat::I16 => {
            let arr: [u8; 2] = [bytes[0], bytes[1]];
            i16::from_le_bytes(arr) as f32 / 32768.0
        }
        SampleFormat::I24 => {
            let raw = (bytes[0] as i32) | ((bytes[1] as i32) << 8) | ((bytes[2] as i32) << 16);
            let signed = if raw & 0x0080_0000 != 0 {
                raw | !0x00ff_ffff
            } else {
                raw
            };
            signed as f32 / 8_388_608.0
        }
        SampleFormat::I32 => {
            let arr: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
            i32::from_le_bytes(arr) as f32 / 2_147_483_648.0
        }
    }
}

fn normalize_level(rms: f32) -> f32 {
    if !rms.is_finite() || rms <= 0.00001 {
        return 0.0;
    }
    // Map -60 dBFS..0 dBFS to 0..1 without hiding quiet speech.
    let db = 20.0 * rms.log10();
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}


#[cfg(test)]
mod pcm_tests {
    use super::*;

    #[test]
    fn converts_stereo_input_to_fixed_pcm_chunks() {
        let mut processor = PcmProcessor::new(48_000, 2, SampleFormat::I16);
        let mut input = Vec::new();
        for _ in 0..4_000 {
            input.extend_from_slice(&16_384i16.to_le_bytes());
            input.extend_from_slice(&16_384i16.to_le_bytes());
        }
        let mut chunks = Vec::new();
        processor.push_bytes(&input, &mut chunks);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].0.len(), CHUNK_BYTES);
        assert!(chunks[0].1 > 0.0);
    }
}
