#[cfg(feature = "app")]
pub mod capture;
pub mod resample;
pub mod ring;
pub mod wav;

use std::time::Duration;

pub const TARGET_SR: u32 = 16_000;

/// The longest audio Draft transcribes in one piece: a live capture past it
/// drops its oldest audio, and a **Transcription run** refuses a longer file. Fixed, not
/// per-**Provider** and not configurable.
///
/// Every upload is a `wav` at `TARGET_SR`, so ten minutes is ~19 MB, inside
/// OpenAI's 25 MB ceiling with headroom. Anything past this is the chunked
/// long-form problem, which is deliberately a separate project.
pub const MAX_DURATION: Duration = Duration::from_secs(10 * 60);
const _: () = assert!(MAX_DURATION.as_secs() as usize * wav::BYTES_PER_SECOND < 25_000_000);

#[cfg(feature = "app")]
const MAX_SAMPLES: usize = TARGET_SR as usize * MAX_DURATION.as_secs() as usize;

/// The root-mean-square level of `samples`, 0 for none.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Average interleaved frames down to mono, into a caller-owned buffer so a
/// long stream doesn't allocate once per chunk.
///
/// Averaging rather than taking the first channel: speech that sits on one
/// side of a stereo mix would otherwise come back silent. A trailing partial
/// frame is dropped, not averaged over the channels it has as if it were whole.
pub fn downmix(interleaved: &[f32], channels: usize, mono: &mut Vec<f32>) {
    mono.clear();
    if channels <= 1 {
        mono.extend_from_slice(interleaved);
        return;
    }
    mono.reserve(interleaved.len() / channels);
    for frame in interleaved.chunks_exact(channels) {
        mono.push(frame.iter().sum::<f32>() / channels as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech panned hard to one channel must survive the downmix — taking
    /// the first channel instead of averaging would return silence here.
    #[test]
    fn downmix_averages_rather_than_dropping_channels() {
        let mut mono = Vec::new();
        downmix(&[0.0, 1.0, 0.0, 0.5], 2, &mut mono);
        assert_eq!(mono, vec![0.5, 0.25]);
    }

    #[test]
    fn downmix_passes_mono_through() {
        let mut mono = vec![9.0; 3];
        downmix(&[0.1, 0.2], 1, &mut mono);
        assert_eq!(mono, vec![0.1, 0.2]);
    }

    #[test]
    fn downmix_drops_a_trailing_partial_frame() {
        let mut mono = Vec::new();
        downmix(&[0.2, 0.4, 1.0], 2, &mut mono);
        assert_eq!(mono, vec![0.3]);
    }
}
