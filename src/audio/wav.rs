// The WAV every cloud **Provider** is sent, and the last-recording dump:
// 16-bit mono at `TARGET_SR`.

use anyhow::Result;
use std::io::Cursor;

use super::TARGET_SR;

const BITS_PER_SAMPLE: u16 = 16;
const BYTES_PER_SAMPLE: usize = BITS_PER_SAMPLE as usize / 8;
/// A canonical PCM WAV header: RIFF, `fmt ` and `data` chunk headers.
const HEADER_BYTES: usize = 44;

/// The encoded size of one second of audio, header aside.
pub const BYTES_PER_SECOND: usize = TARGET_SR as usize * BYTES_PER_SAMPLE;

/// 16 kHz mono f32 PCM in [-1.0, 1.0] as a WAV file's bytes. Full scale maps
/// to i16's range; anything past it is clipped rather than wrapped round to
/// the opposite sign.
pub fn encode(samples: &[f32]) -> Result<Vec<u8>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: TARGET_SR,
        bits_per_sample: BITS_PER_SAMPLE,
        sample_format: hound::SampleFormat::Int,
    };
    let mut buf: Vec<u8> = Vec::with_capacity(samples.len() * BYTES_PER_SAMPLE + HEADER_BYTES);
    {
        let cursor = Cursor::new(&mut buf);
        let mut w = hound::WavWriter::new(cursor, spec)?;
        for &s in samples {
            let clamped = s.clamp(-1.0, 1.0);
            let v = (clamped * i16::MAX as f32) as i16;
            w.write_sample(v)?;
        }
        w.finalize()?;
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_encodes_as_16_bit_mono_wav_and_clips_past_full_scale() {
        let samples = [0.0, 0.5, -0.5, 1.0, -1.0, 1.7, -3.0];
        let bytes = encode(&samples).unwrap();

        let mut r = hound::WavReader::new(Cursor::new(bytes)).expect("a readable WAV");
        let spec = r.spec();
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.bits_per_sample),
            (1, TARGET_SR, 16)
        );
        assert_eq!(spec.sample_format, hound::SampleFormat::Int);
        let read: Vec<i16> = r.samples::<i16>().map(|s| s.unwrap()).collect();
        assert_eq!(
            read,
            [0, 16_383, -16_383, i16::MAX, -i16::MAX, i16::MAX, -i16::MAX]
        );
    }

    #[test]
    fn a_second_of_audio_is_bytes_per_second_long() {
        let header = encode(&[]).unwrap().len();
        let second = encode(&vec![0.0; TARGET_SR as usize]).unwrap().len();
        assert_eq!(second - header, BYTES_PER_SECOND);
    }
}
