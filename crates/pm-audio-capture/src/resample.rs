//! Streaming mono resampler to 16 kHz (rubato FFT resampler, anti-aliased). Falls back to plain decimation
//! when the resampler cannot be built, so audio is never lost because of an exotic device rate.

use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use crate::TARGET_RATE;

const CHUNK: usize = 1024;

pub struct Resampler16k {
    rate: u32,
    inner: Option<Fft<f32>>,
    pending: Vec<f32>,
    /// Fallback phase accumulator for linear interpolation.
    frac: f64,
    last: f32,
}

impl Resampler16k {
    pub fn new(rate: u32) -> Self {
        let inner = if rate == TARGET_RATE || rate == 0 {
            None
        } else {
            match Fft::<f32>::new(rate as usize, TARGET_RATE as usize, CHUNK, 1, FixedSync::Input) {
                Ok(r) => Some(r),
                Err(e) => {
                    tracing::warn!("resampler for {rate} Hz could not be built ({e}); using linear interpolation");
                    None
                }
            }
        };
        Self { rate, inner, pending: Vec::new(), frac: 0.0, last: 0.0 }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Feeds mono samples at the input rate, returns whatever 16 kHz samples are ready.
    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        if self.rate == TARGET_RATE || self.rate == 0 {
            return input.to_vec();
        }
        let Some(r) = self.inner.as_mut() else {
            return linear(input, self.rate, &mut self.frac, &mut self.last);
        };
        self.pending.extend_from_slice(input);
        let mut out = Vec::with_capacity(input.len() * TARGET_RATE as usize / self.rate as usize + 64);
        loop {
            let need = r.input_frames_next();
            if self.pending.len() < need {
                break;
            }
            let cap = r.output_frames_max();
            let mut buf = vec![0f32; cap];
            let written = {
                let Ok(inp) = InterleavedSlice::new(&self.pending[..need], 1, need) else { break };
                let Ok(mut outp) = InterleavedSlice::new_mut(&mut buf, 1, cap) else { break };
                match r.process_into_buffer(&inp, &mut outp, None) {
                    Ok((_, w)) => w,
                    Err(e) => {
                        tracing::warn!("resample failed: {e}");
                        0
                    }
                }
            };
            out.extend_from_slice(&buf[..written]);
            self.pending.drain(..need);
        }
        out
    }
}

fn linear(input: &[f32], rate: u32, frac: &mut f64, last: &mut f32) -> Vec<f32> {
    let step = rate as f64 / TARGET_RATE as f64;
    let mut out = Vec::with_capacity((input.len() as f64 / step) as usize + 1);
    let mut pos = *frac;
    while pos < input.len() as f64 {
        let i = pos.floor() as usize;
        let t = (pos - i as f64) as f32;
        let a = if i == 0 && pos < 1.0 { *last } else { input[i.saturating_sub(0)] };
        let b = input.get(i + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * t);
        pos += step;
    }
    *frac = pos - input.len() as f64;
    if let Some(l) = input.last() {
        *last = *l;
    }
    out
}

/// Interleaved f32 to mono (average of the channels).
pub fn downmix(interleaved: &[f32], channels: u16) -> Vec<f32> {
    let c = channels.max(1) as usize;
    if c == 1 {
        return interleaved.to_vec();
    }
    interleaved.chunks_exact(c).map(|f| f.iter().sum::<f32>() / c as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f32, secs: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize).map(|i| (i as f32 / rate as f32 * hz * std::f32::consts::TAU).sin() * 0.5).collect()
    }

    #[test]
    fn passthrough_at_16k() {
        let mut r = Resampler16k::new(16_000);
        assert_eq!(r.push(&[0.1, 0.2]), vec![0.1, 0.2]);
    }

    #[test]
    fn forty_eight_k_becomes_a_third_as_many_samples() {
        let mut r = Resampler16k::new(48_000);
        let out: Vec<f32> = (0..10).flat_map(|_| r.push(&sine(48_000, 440.0, 0.5))).collect();
        // 5 s in, minus what is still buffered (< one chunk) and the filter delay.
        let expect = 5 * 16_000;
        assert!(out.len() > expect - 2_000 && out.len() <= expect, "{}", out.len());
        // The tone survives with about the same amplitude.
        let peak = out[4_000..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((0.4..0.6).contains(&peak), "peak {peak}");
    }

    #[test]
    fn odd_rate_works() {
        let mut r = Resampler16k::new(44_100);
        let out = r.push(&sine(44_100, 300.0, 2.0));
        assert!(out.len() > 28_000, "{}", out.len());
    }

    #[test]
    fn linear_fallback_keeps_length() {
        let (mut f, mut l) = (0.0, 0.0);
        let out = linear(&sine(48_000, 200.0, 1.0), 48_000, &mut f, &mut l);
        assert!((out.len() as i64 - 16_000).abs() < 3);
    }

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
    }
}
