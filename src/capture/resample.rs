//! 48 kHz → 16 kHz conversion for Whisper with a proper anti-alias filter.
//!
//! 48 000 / 16 000 = 3, so the conversion is a decimation by 3 behind a linear-phase FIR
//! low-pass (windowed sinc, Blackman window, [`TAPS`] taps, cutoff [`CUTOFF_HZ`]). Only one
//! output in three is computed (polyphase in effect). The previous linear interpolation
//! let everything between 8 and 24 kHz fold back into the speech band.

use super::SAMPLE_RATE;

/// Output rate (what Whisper expects).
pub const TARGET_RATE: u32 = 16_000;
/// Decimation factor.
pub const FACTOR: usize = (SAMPLE_RATE / TARGET_RATE) as usize;
/// Filter length (odd for a symmetric, integer-delay filter).
pub const TAPS: usize = 127;
/// −6 dB point of the low-pass, below the 8 kHz output Nyquist frequency.
pub const CUTOFF_HZ: f64 = 6_800.0;

/// Low-pass coefficients (unity gain at DC).
pub fn lowpass_taps() -> Vec<f32> {
    let fc = CUTOFF_HZ / f64::from(SAMPLE_RATE);
    let mid = (TAPS - 1) as f64 / 2.0;
    let mut taps: Vec<f64> = (0..TAPS)
        .map(|i| {
            let n = i as f64 - mid;
            let sinc = if n == 0.0 {
                2.0 * fc
            } else {
                (2.0 * std::f64::consts::PI * fc * n).sin() / (std::f64::consts::PI * n)
            };
            let x = 2.0 * std::f64::consts::PI * i as f64 / (TAPS - 1) as f64;
            let blackman = 0.42 - 0.5 * x.cos() + 0.08 * (2.0 * x).cos();
            sinc * blackman
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    for t in &mut taps {
        *t /= sum;
    }
    taps.into_iter().map(|t| t as f32).collect()
}

/// Streaming decimator: push 48 kHz blocks of any size, get 16 kHz samples out.
pub struct Decimator {
    taps: Vec<f32>,
    /// Last `TAPS - 1` input samples plus the current block (reused buffer).
    history: Vec<f32>,
    /// Input index (within `history`) of the next sample to produce output at.
    phase: usize,
}

impl Default for Decimator {
    fn default() -> Self {
        Self::new()
    }
}

impl Decimator {
    pub fn new() -> Self {
        Self {
            taps: lowpass_taps(),
            // Leading zeros stand for the silence before the first sample.
            history: vec![0.0; TAPS - 1],
            phase: TAPS - 1,
        }
    }

    /// Filters and decimates `input`, appending the 16 kHz samples to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.history.extend_from_slice(input);
        while self.phase < self.history.len() {
            let end = self.phase + 1;
            let window = &self.history[end - TAPS..end];
            let acc: f32 = window
                .iter()
                .rev()
                .zip(&self.taps)
                .map(|(x, h)| x * h)
                .sum();
            out.push(acc);
            self.phase += FACTOR;
        }
        // Keep only the samples the next outputs still need.
        let keep_from = self.history.len().saturating_sub(TAPS - 1);
        let keep_from = keep_from.min(self.phase + 1 - TAPS);
        self.history.drain(..keep_from);
        self.phase -= keep_from;
    }

    /// Group delay of the filter in output samples (the FIR is linear phase).
    pub fn delay_out_samples() -> usize {
        (TAPS - 1) / 2 / FACTOR
    }
}

/// Converts a whole 48 kHz buffer to 16 kHz, compensating the filter delay so the
/// output stays time-aligned with the input.
pub fn to_whisper_rate(input: &[f32]) -> Vec<f32> {
    let mut decimator = Decimator::new();
    let mut out = Vec::with_capacity(input.len() / FACTOR + TAPS);
    decimator.process(input, &mut out);
    // Flush the tail of the filter with silence, then drop the leading delay.
    decimator.process(&[0.0; TAPS], &mut out);
    let delay = Decimator::delay_out_samples();
    let wanted = input.len().div_ceil(FACTOR);
    out.into_iter().skip(delay).take(wanted).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| {
                (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(SAMPLE_RATE)).sin() as f32
            })
            .collect()
    }

    /// Output RMS (in dB relative to the input RMS of a unit sine) away from the edges.
    fn gain_db(freq: f64) -> f64 {
        let out = to_whisper_rate(&sine(freq, 48_000));
        let body = &out[400..out.len() - 400];
        let rms =
            (body.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / body.len() as f64).sqrt();
        20.0 * (rms / std::f64::consts::FRAC_1_SQRT_2).log10()
    }

    #[test]
    fn taps_have_unity_dc_gain_and_are_symmetric() {
        let taps = lowpass_taps();
        assert_eq!(taps.len(), TAPS);
        let sum: f32 = taps.iter().sum();
        assert!((sum - 1.0).abs() < 1e-5);
        for i in 0..TAPS / 2 {
            assert!((taps[i] - taps[TAPS - 1 - i]).abs() < 1e-7);
        }
    }

    #[test]
    fn speech_band_passes_flat() {
        for freq in [100.0, 1_000.0, 3_000.0, 5_000.0] {
            let g = gain_db(freq);
            assert!(g.abs() < 0.2, "{freq} Hz: {g:.2} dB");
        }
    }

    #[test]
    fn frequencies_above_output_nyquist_are_rejected() {
        // Without filtering these would alias to 6, 2 and 3 kHz at the 16 kHz output.
        for freq in [10_000.0, 14_000.0, 19_000.0] {
            let g = gain_db(freq);
            assert!(g < -60.0, "{freq} Hz leaks: {g:.1} dB");
        }
    }

    #[test]
    fn output_length_and_timing_match_the_input() {
        let input = vec![0.0f32; 48_000];
        assert_eq!(to_whisper_rate(&input).len(), 16_000);
        // An impulse at 30 ms stays at 30 ms (filter delay compensated).
        let mut impulse = vec![0.0f32; 4_800];
        impulse[1_440] = 1.0;
        let out = to_whisper_rate(&impulse);
        let (peak_index, _) = out.iter().enumerate().fold((0, 0.0f32), |best, (i, v)| {
            if v.abs() > best.1 {
                (i, v.abs())
            } else {
                best
            }
        });
        assert_eq!(peak_index, 480);
        assert!(to_whisper_rate(&[]).is_empty());
    }

    #[test]
    fn streaming_in_odd_block_sizes_matches_one_shot() {
        let input = sine(440.0, 10_007);
        let mut whole = Decimator::new();
        let mut a = Vec::new();
        whole.process(&input, &mut a);
        let mut chunked = Decimator::new();
        let mut b = Vec::new();
        for chunk in input.chunks(331) {
            chunked.process(chunk, &mut b);
        }
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert!((x - y).abs() < 1e-6);
        }
    }
}
