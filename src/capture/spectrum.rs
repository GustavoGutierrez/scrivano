//! Live spectrum of a capture track (spec §5 "Onda, espectro y medidores").
//!
//! The 48 kHz signal goes through the same anti-alias decimator as Whisper's input
//! ([`super::resample::Decimator`]) down to 16 kHz. Every [`HOP`] new samples the last
//! [`FFT_SIZE`] are windowed with a periodic Hann window and transformed with RustFFT.
//! The magnitudes are grouped into [`BANDS`] logarithmic bands between [`LOW_HZ`] and
//! [`HIGH_HZ`]; each band shows its strongest bin, scaled by `4 / N` (Hann coherent gain
//! of 0.5 times the single-sided factor 2), so a bin-centred sine of amplitude `A` reads
//! `A`. Bars follow the target level with a fast attack and a slower release.
//!
//! It is a visual peak-per-band indicator, not a calibrated sound level meter.
//!
//! ## Band edges
//!
//! Band `i` spans `LOW_HZ · (HIGH_HZ / LOW_HZ)^(i / BANDS)` up to the next edge. An edge
//! at `f` Hz becomes bin `ceil(f · N / rate)`, the first bin whose centre is at or above
//! `f`, so band `i` holds the bins `edges[i]..edges[i + 1]`. With N = 2048 at 16 kHz a bin
//! is 7.8125 Hz wide and the narrowest (lowest) band is about 1.6 bins wide, so no band is
//! empty; [`band_edges`] still forces every band to hold at least one bin and keeps the
//! last edge within the single-sided spectrum (`<= N / 2 + 1`).
//!
//! 1 kHz falls exactly on bin 128. Edges 17 and 18 are 115.07 → bin 116 and 132.67 →
//! bin 133, so the tone lands in band 17 (counting from 0), as the spec expects.

use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use super::level::amplitude_to_dbfs;
use super::resample::{Decimator, TARGET_RATE};

/// FFT length (128 ms at 16 kHz).
pub const FFT_SIZE: usize = 2048;
/// New samples between two transforms (32 ms at 16 kHz).
pub const HOP: usize = 512;
/// Number of bars.
pub const BANDS: usize = 32;
/// Lower edge of the first band (Hz).
pub const LOW_HZ: f32 = 80.0;
/// Upper edge of the last band (Hz).
pub const HIGH_HZ: f32 = 7_600.0;
/// Level shown as an empty bar (dBFS); 0 dBFS is a full bar.
pub const FLOOR_DBFS: f32 = -72.0;
/// Time constant while a bar rises (s).
pub const ATTACK_SECS: f32 = 0.035;
/// Time constant while a bar falls (s).
pub const RELEASE_SECS: f32 = 0.22;

/// Seconds between two transforms of the live stream.
pub fn hop_secs() -> f32 {
    HOP as f32 / TARGET_RATE as f32
}

/// FFT bin index of every band edge: band `i` is `edges[i]..edges[i + 1]`.
///
/// Guarantees: strictly increasing (no empty band), first edge >= 1 (DC excluded) and
/// last edge <= `FFT_SIZE / 2 + 1` (single-sided spectrum).
pub fn band_edges() -> [usize; BANDS + 1] {
    let rate = TARGET_RATE as f32;
    let ratio = HIGH_HZ / LOW_HZ;
    let max_edge = FFT_SIZE / 2 + 1;
    let mut edges = [0usize; BANDS + 1];
    let mut previous = 0usize;
    for (i, edge) in edges.iter_mut().enumerate() {
        let hz = LOW_HZ * ratio.powf(i as f32 / BANDS as f32);
        let bin = (hz * FFT_SIZE as f32 / rate).ceil() as usize;
        // At least one bin per band, never past the single-sided spectrum.
        let bin = if i == 0 {
            bin.max(1)
        } else {
            bin.max(previous + 1)
        };
        *edge = bin.min(max_edge);
        previous = *edge;
    }
    edges
}

/// Periodic Hann window of `len` samples (`0.5 − 0.5·cos(2πi/len)`).
pub fn periodic_hann(len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / len as f32).cos())
        .collect()
}

/// Height (0..=1) of a bar for a band amplitude (0..=1).
pub fn bar_target(amplitude: f32) -> f32 {
    ((amplitude_to_dbfs(amplitude) - FLOOR_DBFS) / -FLOOR_DBFS).clamp(0.0, 1.0)
}

/// Moves `bar` towards `target` after `dt` seconds (attack when rising, release when
/// falling).
pub fn smooth(bar: f32, target: f32, dt: f32) -> f32 {
    let tau = if target > bar {
        ATTACK_SECS
    } else {
        RELEASE_SECS
    };
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    bar + (target - bar) * (1.0 - (-dt / tau).exp())
}

/// Window levels returned by [`Spectrum::update`] (dBFS of the 16 kHz window).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowLevels {
    pub rms_dbfs: f32,
    pub peak_dbfs: f32,
}

/// One FFT instance with its window, band edges and smoothed bars.
pub struct Spectrum {
    fft: Arc<dyn Fft<f32>>,
    work: Vec<Complex32>,
    scratch: Vec<Complex32>,
    hann: Vec<f32>,
    edges: [usize; BANDS + 1],
    bars: [f32; BANDS],
}

impl Default for Spectrum {
    fn default() -> Self {
        Self::new()
    }
}

impl Spectrum {
    pub fn new() -> Self {
        let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        let scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
        Self {
            fft,
            work: vec![Complex32::default(); FFT_SIZE],
            scratch,
            hann: periodic_hann(FFT_SIZE),
            edges: band_edges(),
            bars: [0.0; BANDS],
        }
    }

    /// Current bar heights (0..=1), lowest band first.
    pub fn bars(&self) -> &[f32; BANDS] {
        &self.bars
    }

    /// Drops the bars to zero (pause, view hidden).
    pub fn clear(&mut self) {
        self.bars = [0.0; BANDS];
    }

    /// Transforms one chronological 16 kHz window and moves the bars `dt` seconds forward.
    pub fn update(&mut self, pcm: &[f32; FFT_SIZE], dt: f32) -> WindowLevels {
        let mut sum = 0.0f64;
        let mut peak = 0.0f32;
        for ((slot, &x), &w) in self.work.iter_mut().zip(pcm.iter()).zip(&self.hann) {
            sum += f64::from(x) * f64::from(x);
            peak = peak.max(x.abs());
            *slot = Complex32::new(x * w, 0.0);
        }
        self.fft
            .process_with_scratch(&mut self.work, &mut self.scratch);
        let scale = 4.0 / FFT_SIZE as f32;
        for (band, bar) in self.bars.iter_mut().enumerate() {
            let (start, end) = (self.edges[band], self.edges[band + 1]);
            let strongest = self
                .work
                .get(start..end)
                .unwrap_or(&[])
                .iter()
                .map(|v| v.norm())
                .fold(0.0f32, f32::max);
            *bar = smooth(*bar, bar_target(strongest * scale), dt);
        }
        WindowLevels {
            rms_dbfs: amplitude_to_dbfs((sum / FFT_SIZE as f64).sqrt() as f32),
            peak_dbfs: amplitude_to_dbfs(peak),
        }
    }
}

/// Spectrum of a live 48 kHz track: decimates to 16 kHz and transforms every [`HOP`]
/// samples over the last [`FFT_SIZE`].
pub struct LiveSpectrum {
    decimator: Decimator,
    decimated: Vec<f32>,
    /// Last `FFT_SIZE` samples at 16 kHz, oldest first.
    window: Box<[f32; FFT_SIZE]>,
    /// New samples since the last transform.
    pending: usize,
    spectrum: Spectrum,
}

impl Default for LiveSpectrum {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveSpectrum {
    pub fn new() -> Self {
        Self {
            decimator: Decimator::new(),
            decimated: Vec::with_capacity(HOP * 2),
            window: Box::new([0.0; FFT_SIZE]),
            pending: 0,
            spectrum: Spectrum::new(),
        }
    }

    /// Feeds 48 kHz samples. Returns how many transforms ran.
    pub fn push(&mut self, samples_48k: &[f32]) -> usize {
        self.decimated.clear();
        self.decimator.process(samples_48k, &mut self.decimated);
        let mut transforms = 0;
        let mut rest: &[f32] = &self.decimated;
        while !rest.is_empty() {
            let take = rest.len().min(HOP - self.pending);
            let (now, later) = rest.split_at(take);
            self.window.copy_within(take.., 0);
            self.window[FFT_SIZE - take..].copy_from_slice(now);
            self.pending += take;
            rest = later;
            if self.pending == HOP {
                self.pending = 0;
                self.spectrum.update(&self.window, hop_secs());
                transforms += 1;
            }
        }
        transforms
    }

    pub fn bars(&self) -> &[f32; BANDS] {
        self.spectrum.bars()
    }

    /// Forgets the signal and the bars (pause, view hidden, new device).
    pub fn reset(&mut self) {
        self.decimator = Decimator::new();
        self.window.fill(0.0);
        self.pending = 0;
        self.spectrum.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strongest(bars: &[f32]) -> usize {
        bars.iter()
            .enumerate()
            .fold(
                (0, f32::MIN),
                |best, (i, v)| {
                    if *v > best.1 {
                        (i, *v)
                    } else {
                        best
                    }
                },
            )
            .0
    }

    fn tone_16k(amplitude: f32, freq: f32) -> [f32; FFT_SIZE] {
        std::array::from_fn(|i| {
            amplitude * (std::f32::consts::TAU * freq * i as f32 / TARGET_RATE as f32).sin()
        })
    }

    #[test]
    fn one_khz_at_half_scale_matches_the_acceptance_numbers() {
        // Spec §9 P1 · Espectro: peak −6.02 dBFS, RMS −9.03 dBFS, strongest band 17.
        let mut s = Spectrum::new();
        let levels = s.update(&tone_16k(0.5, 1_000.0), 0.2);
        assert!(
            (levels.rms_dbfs + 9.03).abs() < 0.02,
            "rms {}",
            levels.rms_dbfs
        );
        assert!(
            (levels.peak_dbfs + 6.02).abs() < 0.02,
            "peak {}",
            levels.peak_dbfs
        );
        assert_eq!(strongest(s.bars()), 17);
        // 4/N compensation: the band reads the tone's amplitude (−6.02 dBFS).
        let expected = bar_target(0.5);
        let settled = 1.0 - (-0.2f32 / ATTACK_SECS).exp();
        assert!((s.bars()[17] - expected * settled).abs() < 1e-3);
        assert!((expected - (72.0 - 6.0206) / 72.0).abs() < 1e-4);
    }

    #[test]
    fn one_khz_through_the_48k_stream_lands_in_band_17() {
        let mut live = LiveSpectrum::new();
        let input: Vec<f32> = (0..48_000)
            .map(|i| 0.5 * (std::f32::consts::TAU * 1_000.0 * i as f32 / 48_000.0).sin())
            .collect();
        let transforms: usize = input.chunks(960).map(|c| live.push(c)).sum();
        // 16 000 samples at 16 kHz / 512 per hop.
        assert_eq!(transforms, 31);
        assert_eq!(strongest(live.bars()), 17);
        assert!((live.bars()[17] - bar_target(0.5)).abs() < 0.01);
        // Neighbouring bands only see window leakage far below the tone.
        assert!(live.bars()[15] < 0.2 && live.bars()[19] < 0.2);
    }

    #[test]
    fn silence_shows_no_bars() {
        let mut s = Spectrum::new();
        s.update(&[0.0; FFT_SIZE], 0.2);
        assert!(s.bars().iter().all(|b| *b == 0.0));
        // Dither-level noise (about −90 dBFS) stays under the −72 dBFS floor.
        let noise: [f32; FFT_SIZE] = std::array::from_fn(|i| if i % 2 == 0 { 3e-5 } else { -3e-5 });
        s.update(&noise, 0.2);
        assert!(s.bars().iter().all(|b| *b == 0.0), "{:?}", s.bars());
        let mut live = LiveSpectrum::new();
        live.push(&vec![0.0; 48_000]);
        assert!(live.bars().iter().all(|b| *b == 0.0));
    }

    #[test]
    fn band_edges_are_monotonic_and_within_the_spectrum() {
        let edges = band_edges();
        assert!(edges[0] >= 1);
        assert!(edges[BANDS] <= FFT_SIZE / 2 + 1);
        for pair in edges.windows(2) {
            assert!(pair[1] > pair[0], "empty band in {edges:?}");
        }
        // First and last edges are the bins of 80 Hz and 7600 Hz.
        let bin_hz = TARGET_RATE as f32 / FFT_SIZE as f32;
        assert_eq!(edges[0], (80.0 / bin_hz).ceil() as usize);
        assert_eq!(edges[0], 11);
        assert_eq!(edges[BANDS], 973);
        // 1 kHz is bin 128, inside band 17 = bins 116..133.
        assert_eq!((edges[17], edges[18]), (116, 133));
    }

    #[test]
    fn every_band_bin_lies_between_80_and_7600_hz() {
        let edges = band_edges();
        let bin_hz = TARGET_RATE as f32 / FFT_SIZE as f32;
        for band in 0..BANDS {
            for bin in edges[band]..edges[band + 1] {
                let hz = bin as f32 * bin_hz;
                assert!((LOW_HZ..HIGH_HZ).contains(&hz), "band {band} bin {bin}");
            }
        }
    }

    #[test]
    fn bars_rise_fast_and_fall_slowly() {
        let up = smooth(0.0, 1.0, 0.035);
        assert!(
            (up - (1.0 - (-1.0f32).exp())).abs() < 1e-6,
            "one attack constant"
        );
        let down = smooth(1.0, 0.0, 0.035);
        assert!(down > 0.8, "release is slower: {down}");
        assert_eq!(smooth(0.5, 1.0, 0.0), 0.5);
        assert_eq!(smooth(0.5, 1.0, f32::NAN), 0.5);
        assert_eq!(smooth(0.5, 1.0, -1.0), 0.5);
        // Many release steps reach zero.
        let mut bar = 1.0;
        for _ in 0..100 {
            bar = smooth(bar, 0.0, hop_secs());
        }
        assert!(bar < 1e-3);
    }

    #[test]
    fn periodic_hann_starts_at_zero_and_peaks_in_the_middle() {
        let w = periodic_hann(8);
        assert_eq!(w.len(), 8);
        assert!(w[0].abs() < 1e-7);
        assert!((w[4] - 1.0).abs() < 1e-6);
        // Periodic, not symmetric: the last sample is not zero.
        assert!(w[7] > 0.1);
    }

    #[test]
    fn reset_clears_the_live_bars() {
        let mut live = LiveSpectrum::new();
        let input: Vec<f32> = (0..9_600)
            .map(|i| 0.5 * (std::f32::consts::TAU * 1_000.0 * i as f32 / 48_000.0).sin())
            .collect();
        live.push(&input);
        assert!(live.bars()[17] > 0.5);
        live.reset();
        assert!(live.bars().iter().all(|b| *b == 0.0));
    }
}
