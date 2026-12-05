// cpal capture stream. A `Capture` is opened at session START and dropped
// (= stopped) at STOP — or, with **Pre-roll** on, a `PreRoll` is opened once
// and kept open while Draft idles, each Session taking a `Capture` on it
// (`PreRoll::session`).
//
// We allocate inside the callback (the i16/u16 conversion, scratch grows in
// the resampler) — not strictly RT-safe but the allocations are small and
// amortized, and audio glitches under transient load are tolerable in a PTT
// app since transcription is post-hoc.

use crate::audio::{downmix, resample::StreamingResampler, ring::Buffer, MAX_SAMPLES, TARGET_SR};
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// How much audio from before the press a Session starts with.
const PRE_ROLL_SAMPLES: usize = TARGET_SR as usize * 300 / 1000;

/// One Session's audio: a stream of its own, or a handle on a [`PreRoll`]'s.
pub struct Capture {
    /// Shared with the pre-roll stream this was taken on, if any; the stream
    /// stops when the last holder drops.
    _stream: Rc<cpal::Stream>,
    pub buffer: Buffer,
    /// How many of the buffer's samples are from before the press. `Some`
    /// when taken on a pre-roll stream: dropping it returns the buffer to
    /// holding only the pre-roll.
    pre_roll: Option<usize>,
}

impl Capture {
    /// Samples this Session started with, from before the press.
    pub fn pre_roll_samples(&self) -> usize {
        self.pre_roll.unwrap_or(0)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if self.pre_roll.is_some() {
            self.buffer.disarm();
        }
    }
}

/// The stream **Pre-roll** keeps open while Draft idles, holding only the last
/// moment of audio until a Session takes a handle with [`Self::session`].
pub struct PreRoll {
    stream: Rc<cpal::Stream>,
    buffer: Buffer,
    /// Set by the stream's error callback (an unplugged device, say).
    failed: Arc<AtomicBool>,
    device: Option<String>,
}

impl PreRoll {
    pub fn open(preferred: Option<&str>) -> Result<Self> {
        let buffer = Buffer::with_pre_roll(PRE_ROLL_SAMPLES, MAX_SAMPLES);
        let (stream, failed) = open_stream(preferred, &buffer)?;
        Ok(Self {
            stream: Rc::new(stream),
            buffer,
            failed,
            device: preferred.map(str::to_owned),
        })
    }

    /// The input device this was asked to open, as `open` was given it.
    pub fn device(&self) -> Option<&str> {
        self.device.as_deref()
    }

    /// The RMS level of the last `n` samples, 0 once the stream has failed:
    /// what a level meter shows.
    pub fn rms(&self, n: usize) -> f32 {
        if self.failed.load(Ordering::Relaxed) {
            return 0.0;
        }
        self.buffer.with_tail(n, crate::audio::rms)
    }

    /// A Session's handle on this stream, starting with the audio from just
    /// before now. `None` once the stream has failed, for the caller to reopen
    /// it or fall back to a stream of the Session's own.
    pub fn session(&self) -> Option<Capture> {
        if self.failed.load(Ordering::Relaxed) {
            return None;
        }
        let pre_roll = self.buffer.arm();
        Some(Capture {
            _stream: self.stream.clone(),
            buffer: self.buffer.clone(),
            pre_roll: Some(pre_roll),
        })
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
/// else the only one whose name matches but for Windows' instance number,
/// else the system default. A configured-but-absent device (unplugged mic)
/// falls back to default rather than failing the session.
fn resolve_device(host: &cpal::Host, preferred: Option<&str>) -> Result<cpal::Device> {
    if let Some(name) = preferred {
        if let Ok(devices) = host.input_devices() {
            let named: Vec<(String, cpal::Device)> =
                devices.filter_map(|d| Some((d.name().ok()?, d))).collect();
            if let Some((_, d)) = named.iter().find(|(n, _)| n == name) {
                return Ok(d.clone());
            }
            let base = base_name(name);
            let mut same = named.into_iter().filter(|(n, _)| base_name(n) == base);
            if let (Some((found, d)), None) = (same.next(), same.next()) {
                tracing::info!(device = %name, %found, "preferred input device renumbered");
                return Ok(d);
            }
        }
        tracing::warn!(device = %name, "preferred input device not found; using default");
    }
    host.default_input_device()
        .ok_or_else(|| anyhow!("no default input device"))
}

/// A device name without the instance number Windows puts in front of the
/// hardware's name when several endpoints share it, which it renumbers on a
/// replug or reboot: "Analog 1/2 (3- E2x2)" is "Analog 1/2 (E2x2)".
fn base_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(i) = rest.find('(') {
        out.push_str(&rest[..=i]);
        rest = &rest[i + 1..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 && rest[digits..].starts_with("- ") {
            rest = &rest[digits + 2..];
        }
    }
    out.push_str(rest);
    out
}

impl Capture {
    /// Open an input stream that records for one Session from now.
    pub fn start(preferred: Option<&str>) -> Result<Self> {
        let buffer = Buffer::new(TARGET_SR as usize * 5, MAX_SAMPLES);
        let (stream, _failed) = open_stream(preferred, &buffer)?;
        Ok(Self {
            _stream: Rc::new(stream),
            buffer,
            pre_roll: None,
        })
    }
}

/// Open and start an input stream that feeds `buffer` 16 kHz mono. The flag
/// it returns is set if the stream later fails.
fn open_stream(
    preferred: Option<&str>,
    buffer: &Buffer,
) -> Result<(cpal::Stream, Arc<AtomicBool>)> {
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

    let mut resampler = StreamingResampler::new(input_sr, TARGET_SR)?;
    let channels = input_channels as usize;
    let buffer_cb = buffer.clone();
    let mut mono = Vec::new();
    let mut feed = move |samples: &[f32]| {
        downmix(samples, channels, &mut mono);
        buffer_cb.extend(resampler.process(&mono));
    };

    let failed = Arc::new(AtomicBool::new(false));
    let failed_cb = failed.clone();
    let err_fn = move |err| {
        tracing::error!(?err, "cpal stream error");
        failed_cb.store(true, Ordering::Relaxed);
    };

    let stream = match sample_format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &stream_cfg,
            move |data: &[f32], _: &_| feed(data),
            err_fn,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[i16], _: &_| {
                // Divide by 32768 (not i16::MAX = 32767) so the most-negative
                // sample i16::MIN maps to exactly -1.0 and stays in [-1, 1].
                let f: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                feed(&f);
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
                feed(&f);
            },
            err_fn,
            None,
        )?,
        other => return Err(anyhow!("unsupported sample format: {other:?}")),
    };

    stream.play()?;
    Ok((stream, failed))
}

#[cfg(test)]
mod tests {
    use super::base_name;

    #[test]
    fn a_renumbered_device_keeps_its_base_name() {
        assert_eq!(base_name("Analog 1/2 (3- E2x2)"), "Analog 1/2 (E2x2)");
        assert_eq!(
            base_name("Analog 1/2 (2- E2x2)"),
            base_name("Analog 1/2 (3- E2x2)")
        );
        // Only a number-dash-space right after a bracket is Windows'.
        assert_eq!(
            base_name("Microphone Array (Realtek(R) Audio)"),
            "Microphone Array (Realtek(R) Audio)"
        );
        assert_eq!(base_name("Mic (12-bit)"), "Mic (12-bit)");
        assert_ne!(
            base_name("Analog 1/2 (E2x2)"),
            base_name("Analog 3/4 (E2x2)")
        );
    }
}
