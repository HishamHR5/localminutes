//! Microphone capture with `cpal` (shared by macOS and Windows).
//!
//! A worker thread owns the input stream. The audio callback only copies
//! samples into a channel; the worker resamples and writes them. The worker
//! builds the stream again when the default input device changes, when the
//! stream reports an error, or when no data arrives (for example after sleep).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, SizedSample, StreamConfig};

use crate::resample::{MonoResampler, downmix, to_i16};
use crate::track::TrackWriter;
use crate::{CaptureEvent, EventSink, lock};

const TRACK: &str = "me";
/// Rebuild the stream when no data arrives for this long.
const STALL_TIMEOUT: Duration = Duration::from_secs(3);
/// How often the worker checks for a new default input device.
const DEVICE_CHECK: Duration = Duration::from_secs(2);
/// Warn when the mic gives only digital silence for this long.
const SILENCE_WARNING: Duration = Duration::from_secs(15);

pub struct MicCapture {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl MicCapture {
    pub fn start(track: Arc<Mutex<TrackWriter>>, rate: u32, events: EventSink) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let worker = std::thread::Builder::new()
            .name("lm-mic".into())
            .spawn(move || worker(track, rate, stop2, events))
            .expect("cannot start the mic thread");
        Self { stop, worker: Some(worker) }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn worker(track: Arc<Mutex<TrackWriter>>, rate: u32, stop: Arc<AtomicBool>, events: EventSink) {
    let mut announced_missing = false;
    while !stop.load(Ordering::SeqCst) {
        match run_stream(&track, rate, &stop, &events) {
            Ok(reason) => {
                announced_missing = false;
                if !stop.load(Ordering::SeqCst) {
                    events(CaptureEvent::SourceStopped { track: TRACK, reason: reason.to_string() });
                }
            }
            Err(e) => {
                if !announced_missing {
                    events(CaptureEvent::Warning { track: TRACK, message: format!("microphone not available: {e:#}") });
                    announced_missing = true;
                }
                sleep_unless_stopped(&stop, Duration::from_secs(1));
            }
        }
    }
}

fn sleep_unless_stopped(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Runs one input stream until stop, device change, error or stall.
/// Returns the reason why the stream ended.
fn run_stream(track: &Arc<Mutex<TrackWriter>>, rate: u32, stop: &AtomicBool, events: &EventSink) -> Result<&'static str> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or_else(|| anyhow!("no default input device"))?;
    let device_id = device.id().ok();
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "unknown device".into());
    let supported = device.default_input_config().context("cannot read the input configuration")?;
    let config: StreamConfig = supported.config();
    let channels = usize::from(config.channels);
    let in_rate = config.sample_rate;

    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(256);
    let failed = Arc::new(AtomicBool::new(false));
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config, tx, failed.clone())?,
        SampleFormat::I16 => build::<i16>(&device, config, tx, failed.clone())?,
        SampleFormat::I32 => build::<i32>(&device, config, tx, failed.clone())?,
        SampleFormat::U16 => build::<u16>(&device, config, tx, failed.clone())?,
        other => return Err(anyhow!("unsupported sample format {other:?}")),
    };
    stream.play().context("cannot start the input stream")?;

    let mut resampler = MonoResampler::new(in_rate, rate)?;
    lock(track).pad_to_now("microphone started")?;
    events(CaptureEvent::SourceStarted { track: TRACK, detail: format!("{name} ({in_rate} Hz, {channels} ch)") });

    let mut last_data = Instant::now();
    let mut last_sound = Instant::now();
    let mut warned_silence = false;
    let mut last_device_check = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok("stopped");
        }
        if failed.load(Ordering::SeqCst) {
            return Ok("stream error");
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(buf) => {
                last_data = Instant::now();
                if buf.iter().any(|s| s.abs() > 1e-5) {
                    last_sound = last_data;
                    warned_silence = false;
                }
                let mono = downmix(&buf, channels);
                let out = resampler.process(&mono)?;
                lock(track).write_live(&to_i16(&out), "microphone sent no data")?;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok("stream closed"),
        }
        if last_data.elapsed() > STALL_TIMEOUT {
            return Ok("no data (sleep or device problem)");
        }
        if !warned_silence && last_sound.elapsed() > SILENCE_WARNING {
            warned_silence = true;
            events(CaptureEvent::Warning {
                track: TRACK,
                message: "the microphone gives only silence: it is muted, or the app has no \
                          Microphone permission (System Settings > Privacy & Security > Microphone)"
                    .into(),
            });
        }
        if last_device_check.elapsed() > DEVICE_CHECK {
            last_device_check = Instant::now();
            let now_default = host.default_input_device().and_then(|d| d.id().ok());
            if now_default.is_some() && now_default != device_id {
                return Ok("default input device changed");
            }
        }
    }
}

fn build<T>(
    device: &cpal::Device,
    config: StreamConfig,
    tx: SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    T: SizedSample + Send + 'static,
    f32: cpal::FromSample<T>,
{
    let stream = device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _info| {
                let buf: Vec<f32> = data.iter().map(|s| cpal::Sample::to_sample::<f32>(*s)).collect();
                // Never block the audio thread. If the worker is behind, drop the buffer.
                let _ = tx.try_send(buf);
            },
            move |err| {
                tracing::warn!("microphone stream error: {err}");
                failed.store(true, Ordering::SeqCst);
            },
            None,
        )
        .context("cannot open the microphone")?;
    Ok(stream)
}
