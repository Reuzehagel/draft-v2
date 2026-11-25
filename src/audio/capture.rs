// cpal capture stream. Opened at session START, dropped (= stopped) at STOP —
// or, with **Pre-roll** on, opened once and kept open while Draft idles, each
// Session taking a handle on it (`Capture::session`).
//
// The callback does three things, in order: downmix to mono, resample to 16k,
// append to the shared buffer. We allocate inside the callback (the i16/u16
// conversion, scratch grows in the resampler) — not strictly RT-safe but the
// allocations are small and amortized, and audio glitches under transient
// load are tolerable in a PTT app since transcription is post-hoc.

use crate::audio::{downmix, resample::StreamingResampler, ring::Buffer, MAX_SAMPLES, TARGET_SR};
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// How much audio from before the press a Session starts with.
const PRE_ROLL_SAMPLES: usize = TARGET_SR as usize * 300 / 1000;

pub struct Capture {
    /// Shared between a pre-roll stream and the Session handles taken on it;
    /// the stream stops when the last of them drops.
    _stream: Rc<cpal::Stream>,
    pub buffer: Buffer,
    /// Set by the stream's error callback (an unplugged device, say).
    failed: Arc<AtomicBool>,
    /// This is a Session's handle on a pre-roll stream: dropping it returns
    /// the buffer to holding only the pre-roll.
    session: bool,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if self.session {
            self.buffer.disarm();
        }
    }
}

/// Names of the available input devices, for the Settings picker. Best-effort:
/// returns an empty list if the host can't enumerate.
pub fn input_device_names() -> Vec<String> {
    let host = cpal::default_host();
    match host.input_devices() {
        Ok(devices) => devices.filter_map(|d| d.name().ok()).collect(),
        Err(e) => {
            tracing::warn!(error = %e, "could not enumerate input devices");
            Vec::new()
        }
    }
}

/// Resolve the device to record from: the one whose name matches `preferred`,
/// else the system default. A configured-but-absent device (unplugged mic)
/// falls back to default rather than failing the session.
fn resolve_device(host: &cpal::Host, preferred: Option<&str>) -> Result<cpal::Device> {
    if let Some(name) = preferred {
        if let Ok(mut devices) = host.input_devices() {
            if let Some(d) = devices.find(|d| d.name().is_ok_and(|n| n == name)) {
                return Ok(d);
            }
        }
        tracing::warn!(device = %name, "preferred input device not found; using default");
    }
    host.default_input_device()
        .ok_or_else(|| anyhow!("no default input device"))
}

impl Capture {
    /// A Session's handle on this pre-roll stream, starting with the audio
    /// from just before now. `None` once the stream has failed, for the
    /// caller to reopen it or fall back to a stream of the Session's own.
    pub fn session(&self) -> Option<Capture> {
        if self.failed.load(Ordering::Relaxed) {
            return None;
        }
        self.buffer.arm();
        Some(Capture {
            _stream: self._stream.clone(),
            buffer: self.buffer.clone(),
            failed: self.failed.clone(),
            session: true,
        })
    }

    /// Open the input stream. `pre_roll` keeps only the last moment of audio
    /// until a Session takes a handle with [`Self::session`]; without it the
    /// stream records for one Session from now.
    pub fn start(preferred: Option<&str>, pre_roll: bool) -> Result<Self> {
        let host = cpal::default_host();
        let device = resolve_device(&host, preferred)?;
        let device_name = device.name().unwrap_or_else(|_| "unknown".into());
        let cfg = device.default_input_config()?;
        let input_sr = cfg.sample_rate().0;
        let input_channels = cfg.channels();
        let sample_format = cfg.sample_format();
        let stream_cfg: cpal::StreamConfig = cfg.into();

        tracing::info!(
            device = %device_name,
            input_sr,
            input_channels,
            ?sample_format,
            "opening input stream"
        );

        let buffer = if pre_roll {
            Buffer::with_pre_roll(PRE_ROLL_SAMPLES, MAX_SAMPLES)
        } else {
            Buffer::new(TARGET_SR as usize * 5, MAX_SAMPLES)
        };
        let mut resampler = StreamingResampler::new(input_sr, TARGET_SR)?;
        let channels = input_channels as usize;
        let buffer_cb = buffer.clone();
        let mut mono = Vec::new();

        let failed = Arc::new(AtomicBool::new(false));
        let failed_cb = failed.clone();
        let err_fn = move |err| {
            tracing::error!(?err, "cpal stream error");
            failed_cb.store(true, Ordering::Relaxed);
        };

        let stream = match sample_format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &stream_cfg,
                move |data: &[f32], _: &_| {
                    downmix(data, channels, &mut mono);
                    let out = resampler.process(&mono);
                    buffer_cb.extend(out);
                },
                err_fn,
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_input_stream(
                &stream_cfg,
                move |data: &[i16], _: &_| {
                    // Divide by 32768 (not i16::MAX = 32767) so the most-negative
                    // sample i16::MIN maps to exactly -1.0 and stays in [-1, 1].
                    let f: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                    downmix(&f, channels, &mut mono);
                    let out = resampler.process(&mono);
                    buffer_cb.extend(out);
                },
                err_fn,
                None,
            )?,
            cpal::SampleFormat::U16 => device.build_input_stream(
                &stream_cfg,
                move |data: &[u16], _: &_| {
                    let f: Vec<f32> = data
                        .iter()
                        .map(|&s| (s as f32 - 32768.0) / 32768.0)
                        .collect();
                    downmix(&f, channels, &mut mono);
                    let out = resampler.process(&mono);
                    buffer_cb.extend(out);
                },
                err_fn,
                None,
            )?,
            other => return Err(anyhow!("unsupported sample format: {other:?}")),
        };

        stream.play()?;
        Ok(Self {
            _stream: Rc::new(stream),
            buffer,
            failed,
            session: false,
        })
    }
}
