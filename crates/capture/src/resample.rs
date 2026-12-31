//! Down-mix to mono and resample to the target rate (for the microphone).

use anyhow::{Context, Result};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

/// Average of all channels of interleaved samples.
pub fn downmix(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved.chunks_exact(channels).map(|frame| frame.iter().sum::<f32>() / channels as f32).collect()
}

pub fn to_i16(samples: &[f32]) -> Vec<i16> {
    samples.iter().map(|s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16).collect()
}

/// Streaming mono resampler. Feed any number of samples; get the samples
/// that are ready. Uses an FFT resampler with an anti-alias filter.
pub struct MonoResampler {
    inner: Option<Fft<f32>>,
    pending: Vec<f32>,
    out_buf: Vec<f32>,
    /// Output samples still to drop at the start (resampler delay).
    skip: usize,
}

impl MonoResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Result<Self> {
        if in_rate == out_rate {
            return Ok(Self { inner: None, pending: Vec::new(), out_buf: Vec::new(), skip: 0 });
        }
        // About 20 ms per input chunk.
        let chunk = (in_rate / 50).max(64) as usize;
        let fft = Fft::<f32>::new(in_rate as usize, out_rate as usize, chunk, 1, FixedSync::Input)
            .with_context(|| format!("cannot resample {in_rate} Hz to {out_rate} Hz"))?;
        let out_max = fft.output_frames_max();
        let skip = fft.output_delay();
        Ok(Self { inner: Some(fft), pending: Vec::new(), out_buf: vec![0.0; out_max], skip })
    }

    pub fn process(&mut self, input: &[f32]) -> Result<Vec<f32>> {
        let Some(fft) = self.inner.as_mut() else {
            return Ok(input.to_vec());
        };
        self.pending.extend_from_slice(input);
        let mut out = Vec::new();
        loop {
            let need = fft.input_frames_next();
            if self.pending.len() < need {
                break;
            }
            let in_adapter = InterleavedSlice::new(&self.pending[..need], 1, need)?;
            let frames = self.out_buf.len();
            let mut out_adapter = InterleavedSlice::new_mut(&mut self.out_buf[..], 1, frames)?;
            let (used, written) = fft.process_into_buffer(&in_adapter, &mut out_adapter, None)?;
            self.pending.drain(..used);
            let produced = &self.out_buf[..written];
            let drop = self.skip.min(produced.len());
            self.skip -= drop;
            out.extend_from_slice(&produced[drop..]);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin() * 0.5)
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn downmix_averages() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
    }

    #[test]
    fn resample_48k_to_16k_keeps_length_and_tone() {
        let mut r = MonoResampler::new(48_000, 16_000).unwrap();
        let input = sine(48_000, 440.0, 2.0);
        let mut out = Vec::new();
        for block in input.chunks(480) {
            out.extend(r.process(block).unwrap());
        }
        // 2 s at 16 kHz, minus less than one chunk that is still pending.
        assert!(out.len() > 31_000 && out.len() <= 32_000, "{}", out.len());
        let level = rms(&out[1000..]);
        assert!((level - 0.353).abs() < 0.03, "rms {level}");
    }

    #[test]
    fn resample_removes_tones_above_nyquist() {
        let mut r = MonoResampler::new(48_000, 16_000).unwrap();
        let out = r.process(&sine(48_000, 12_000.0, 1.0)).unwrap();
        assert!(rms(&out[1000..]) < 0.01, "aliasing: {}", rms(&out[1000..]));
    }

    #[test]
    fn odd_rate_works() {
        let mut r = MonoResampler::new(44_100, 16_000).unwrap();
        let out = r.process(&sine(44_100, 300.0, 1.0)).unwrap();
        assert!(out.len() > 15_000, "{}", out.len());
    }

    #[test]
    fn same_rate_passes_through() {
        let mut r = MonoResampler::new(16_000, 16_000).unwrap();
        assert_eq!(r.process(&[0.1, 0.2]).unwrap(), vec![0.1, 0.2]);
    }

    #[test]
    fn i16_conversion_clamps() {
        assert_eq!(to_i16(&[2.0, -2.0, 0.0]), vec![32767, -32767, 0]);
    }
}
