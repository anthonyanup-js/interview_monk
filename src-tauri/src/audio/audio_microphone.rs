use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc::{sync_channel, RecvTimeoutError, SyncSender}};
use std::time::Duration;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use super::{CaptureControl, CaptureErrorKind, CaptureEvent, CaptureSession, CaptureStartError, PcmProcessor, SampleFormat};

fn unavailable(message: impl Into<String>) -> CaptureStartError {
    CaptureStartError::new(CaptureErrorKind::SourceUnavailable, message)
}

pub fn verify() -> Result<(), CaptureStartError> {
    cpal::default_host().default_input_device()
        .map(|_| ()).ok_or_else(|| unavailable("No default microphone is available."))
}

fn build_stream<T>(
    device: &cpal::Device, config: &cpal::StreamConfig, tx: SyncSender<Vec<f32>>,
    lost: Arc<AtomicBool>, errors: tokio::sync::mpsc::Sender<CaptureEvent>,
) -> Result<cpal::Stream, CaptureStartError>
where T: SizedSample, f32: FromSample<T> {
    let channels = usize::from(config.channels).max(1);
    device.build_input_stream(config, move |data: &[T], _| {
        let mono: Vec<f32> = data.chunks_exact(channels).map(|frame| {
            frame.iter().map(|sample| sample.to_sample::<f32>()).sum::<f32>() / channels as f32
        }).collect();
        if tx.try_send(mono).is_err() { lost.store(true, Ordering::SeqCst); }
    }, move |error| {
        let _ = errors.try_send(CaptureEvent::SourceLost { message: format!("Microphone capture failed: {error}") });
    }, None).map_err(|error| unavailable(format!("Could not open the microphone: {error}")))
}

pub fn start_capture() -> Result<CaptureSession, CaptureStartError> {
    let control = Arc::new(CaptureControl::new());
    let worker_control = control.clone();
    let (events_tx, events_rx) = tokio::sync::mpsc::channel(32);
    let (ready_tx, ready_rx) = sync_channel(1);
    let handle = std::thread::Builder::new().name("interview-monk-microphone".into()).spawn(move || {
        let result = (|| -> Result<(), CaptureStartError> {
            let device = cpal::default_host().default_input_device()
                .ok_or_else(|| unavailable("No default microphone is available."))?;
            let supported = device.default_input_config()
                .map_err(|error| unavailable(format!("Could not configure the microphone: {error}")))?;
            let format = supported.sample_format();
            let config: cpal::StreamConfig = supported.into();
            let (tx, rx) = sync_channel(16);
            let lost = Arc::new(AtomicBool::new(false));
            macro_rules! stream {
                ($sample:ty) => { build_stream::<$sample>(&device, &config, tx, lost.clone(), events_tx.clone())? };
            }
            let stream = match format {
                cpal::SampleFormat::F32 => stream!(f32),
                cpal::SampleFormat::F64 => stream!(f64),
                cpal::SampleFormat::I8 => stream!(i8),
                cpal::SampleFormat::I16 => stream!(i16),
                cpal::SampleFormat::I32 => stream!(i32),
                cpal::SampleFormat::I64 => stream!(i64),
                cpal::SampleFormat::U8 => stream!(u8),
                cpal::SampleFormat::U16 => stream!(u16),
                cpal::SampleFormat::U32 => stream!(u32),
                cpal::SampleFormat::U64 => stream!(u64),
                _ => return Err(unavailable("The microphone sample format is unsupported.")),
            };
            stream.play().map_err(|error| unavailable(format!("Could not start the microphone: {error}")))?;
            let _ = ready_tx.send(Ok(()));
            let mut processor = PcmProcessor::new(config.sample_rate.0, 1, SampleFormat::F32);
            while !worker_control.is_stopped() {
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(samples) => {
                        if lost.swap(false, Ordering::SeqCst) { let _ = events_tx.try_send(CaptureEvent::Gap); }
                        let mut chunks = Vec::new();
                        processor.push_f32_samples(&samples, &mut chunks);
                        for (pcm, level) in chunks {
                            if events_tx.try_send(CaptureEvent::Chunk { pcm, level }).is_err() {
                                let _ = events_tx.try_send(CaptureEvent::Gap);
                            }
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            drop(stream);
            Ok(())
        })();
        if let Err(error) = result { let _ = ready_tx.send(Err(error)); }
    }).map_err(|_| unavailable("The microphone worker could not start."))?;
    match ready_rx.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(())) => Ok(CaptureSession::from_parts(control, vec![handle], events_rx)),
        Ok(Err(error)) => { control.signal_stop(); let _ = handle.join(); Err(error) }
        Err(_) => { control.signal_stop(); Err(unavailable("Microphone startup timed out. Check microphone permission.")) }
    }
}
