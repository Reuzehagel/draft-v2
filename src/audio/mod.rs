pub mod capture;
pub mod level;
pub mod resample;
pub mod ring;
pub mod wav;

use std::time::Duration;

pub const TARGET_SR: u32 = 16_000;

/// The longest audio Draft transcribes in one piece: a live capture stops
/// growing here, and a **Transcription run** refuses a longer file. Fixed, not
/// per-**Provider** and not configurable.
///
/// Every upload is a `wav` at `TARGET_SR`, so ten minutes is ~19 MB, inside
/// OpenAI's 25 MB ceiling with headroom. Anything past this is the chunked
/// long-form problem, which is deliberately a separate project.
pub const MAX_DURATION: Duration = Duration::from_secs(10 * 60);
const _: () = assert!(MAX_DURATION.as_secs() as usize * wav::BYTES_PER_SECOND < 25_000_000);

pub const MAX_SAMPLES: usize = TARGET_SR as usize * MAX_DURATION.as_secs() as usize;
