//! Levels and signal state of a track (spec §3 and §5).
//!
//! States shown next to each track: "Señal detectada", "Silencio", "Saturación" and
//! "Desconectado". Thresholds follow spec §5: repeated peaks above −1 dBFS warn about
//! clipping; a level below −55 dBFS for 15 s counts as silence (a warning, never a
//! failure). No fragments at all for [`NO_PACKETS_SECS`] is a different thing: the device
//! stopped delivering audio, which is how valid silence is told apart from a lost source.

use std::collections::VecDeque;

/// Peaks above this (dBFS) count as clipping.
pub const CLIP_DBFS: f32 = -1.0;
/// Clipped fragments within [`CLIP_WINDOW_SECS`] that make the track "Saturación".
pub const CLIP_REPEATS: usize = 3;
pub const CLIP_WINDOW_SECS: f64 = 2.0;
/// RMS below this (dBFS) is quiet.
pub const SILENCE_DBFS: f32 = -55.0;
/// Quiet time before the track shows "Silencio".
pub const SILENCE_SECS: f64 = 15.0;
/// Without any fragment for this long the device is considered gone.
pub const NO_PACKETS_SECS: f64 = 2.0;
/// Peaks kept for the live waveform (spec §5: ring of 120 values).
pub const RING_LEN: usize = 120;
/// Samples (48 kHz) summarised by one waveform value: 20 ms.
pub const WAVE_BLOCK_SAMPLES: usize = (super::SAMPLE_RATE / 50) as usize;
/// The meter readout falls at most this fast (dB per second).
pub const METER_RELEASE_DB_PER_SEC: f32 = 24.0;
/// How long the peak readout holds its highest value (s).
pub const PEAK_HOLD_SECS: f32 = 1.5;
/// Quietest level the meter shows.
pub const METER_FLOOR_DBFS: f32 = -60.0;

/// Amplitude (0..=1) to dBFS; silence maps to −120 dBFS.
pub fn amplitude_to_dbfs(amplitude: f32) -> f32 {
    if amplitude.is_finite() && amplitude > 1e-6 {
        20.0 * amplitude.log10()
    } else {
        -120.0
    }
}

/// Peak and RMS of `samples` (both 0..=1).
pub fn peak_and_rms(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mut peak = 0.0f32;
    let mut sum = 0.0f64;
    for &s in samples {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
        sum += f64::from(s) * f64::from(s);
    }
    let rms = (sum / samples.len() as f64).sqrt() as f32;
    (peak.min(1.0), rms.min(1.0))
}

/// Meter position (0–100) on a decibel scale from [`METER_FLOOR_DBFS`] to 0 dBFS.
pub fn meter_percent(rms: f32) -> i32 {
    let db = amplitude_to_dbfs(rms);
    let fraction = ((db - METER_FLOOR_DBFS) / -METER_FLOOR_DBFS).clamp(0.0, 1.0);
    (fraction * 100.0).round() as i32
}

/// Meter position (0..=1) of a level in dBFS on the [`METER_FLOOR_DBFS`]..0 scale.
pub fn meter_fraction(dbfs: f32) -> f32 {
    if !dbfs.is_finite() {
        return 0.0;
    }
    ((dbfs - METER_FLOOR_DBFS) / -METER_FLOOR_DBFS).clamp(0.0, 1.0)
}

/// Live waveform of a track: the largest absolute sample of every 20 ms block
/// ([`WAVE_BLOCK_SAMPLES`]), the last [`RING_LEN`] of them, oldest first.
#[derive(Debug, Clone, Default)]
pub struct WaveformRing {
    ring: VecDeque<f32>,
    /// Samples of the block being filled.
    filled: usize,
    block_peak: f32,
}

impl WaveformRing {
    pub fn new() -> Self {
        Self {
            ring: VecDeque::with_capacity(RING_LEN),
            ..Self::default()
        }
    }

    /// Adds 48 kHz samples; every completed 20 ms block adds one value.
    pub fn push(&mut self, samples: &[f32]) {
        for &s in samples {
            let a = if s.is_finite() { s.abs().min(1.0) } else { 0.0 };
            if a > self.block_peak {
                self.block_peak = a;
            }
            self.filled += 1;
            if self.filled == WAVE_BLOCK_SAMPLES {
                if self.ring.len() == RING_LEN {
                    self.ring.pop_front();
                }
                self.ring.push_back(self.block_peak);
                self.filled = 0;
                self.block_peak = 0.0;
            }
        }
    }

    /// Completed block peaks (0..=1), oldest first.
    pub fn values(&self) -> impl Iterator<Item = f32> + '_ {
        self.ring.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.ring.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }

    pub fn clear(&mut self) {
        self.ring.clear();
        self.filled = 0;
        self.block_peak = 0.0;
    }
}

/// Samples (48 kHz) the RMS readout integrates over: 100 ms.
pub const RMS_WINDOW_SAMPLES: usize = (super::SAMPLE_RATE / 10) as usize;

/// RMS over the last [`RMS_WINDOW_SAMPLES`], from fragment summaries of any length.
///
/// The sound server delivers fragments of uneven size; the RMS of a short slice of a
/// sine is not the sine's RMS, so each fragment's energy is weighted by its length.
#[derive(Debug, Clone, Default)]
pub struct RmsWindow {
    /// (sum of squares, samples) per fragment, oldest first.
    fragments: VecDeque<(f64, usize)>,
    energy: f64,
    samples: usize,
}

impl RmsWindow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a fragment of `len` samples with RMS `rms`; returns the window RMS.
    pub fn push(&mut self, rms: f32, len: usize) -> f32 {
        if len > 0 && rms.is_finite() {
            let energy = f64::from(rms) * f64::from(rms) * len as f64;
            self.fragments.push_back((energy, len));
            self.energy += energy;
            self.samples += len;
            while self.samples > RMS_WINDOW_SAMPLES && self.fragments.len() > 1 {
                if let Some((e, n)) = self.fragments.pop_front() {
                    self.energy -= e;
                    self.samples -= n;
                }
            }
        }
        self.rms()
    }

    pub fn rms(&self) -> f32 {
        if self.samples == 0 {
            return 0.0;
        }
        (self.energy.max(0.0) / self.samples as f64).sqrt() as f32
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Readout ballistics of a meter: the RMS level rises at once and falls at most
/// [`METER_RELEASE_DB_PER_SEC`]; the peak holds [`PEAK_HOLD_SECS`], then falls at the same
/// rate. Levels are dBFS, never below [`METER_FLOOR_DBFS`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterBallistics {
    rms_dbfs: f32,
    peak_dbfs: f32,
    held_for: f32,
}

impl Default for MeterBallistics {
    fn default() -> Self {
        Self {
            rms_dbfs: METER_FLOOR_DBFS,
            peak_dbfs: METER_FLOOR_DBFS,
            held_for: 0.0,
        }
    }
}

impl MeterBallistics {
    pub fn new() -> Self {
        Self::default()
    }

    /// New measured `rms` and `peak` (amplitudes 0..=1) after `dt` seconds.
    pub fn update(&mut self, rms: f32, peak: f32, dt: f32) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let fall = METER_RELEASE_DB_PER_SEC * dt;
        let rms_db = amplitude_to_dbfs(rms).max(METER_FLOOR_DBFS);
        self.rms_dbfs = rms_db.max(self.rms_dbfs - fall).max(METER_FLOOR_DBFS);
        let peak_db = amplitude_to_dbfs(peak).max(METER_FLOOR_DBFS);
        if peak_db >= self.peak_dbfs {
            self.peak_dbfs = peak_db;
            self.held_for = 0.0;
        } else {
            self.held_for += dt;
            if self.held_for > PEAK_HOLD_SECS {
                let falling = (self.held_for - PEAK_HOLD_SECS).min(dt);
                self.peak_dbfs = (self.peak_dbfs - METER_RELEASE_DB_PER_SEC * falling)
                    .max(peak_db)
                    .max(METER_FLOOR_DBFS);
            }
        }
    }

    /// Shown RMS level (dBFS).
    pub fn rms_dbfs(&self) -> f32 {
        self.rms_dbfs
    }

    /// Shown (held) peak (dBFS).
    pub fn peak_dbfs(&self) -> f32 {
        self.peak_dbfs
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Textual state of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalState {
    /// Nothing received yet.
    Waiting,
    Signal,
    Silence,
    Clipping,
    /// Fragments stopped arriving.
    Disconnected,
    /// "Silenciar mi pista" is on: digital silence is recorded on purpose.
    Muted,
}

impl SignalState {
    pub fn label(self) -> &'static str {
        match self {
            SignalState::Waiting => crate::tr!(es: "Esperando sonido", en: "Waiting for sound"),
            SignalState::Signal => crate::tr!(es: "Señal detectada", en: "Signal detected"),
            SignalState::Silence => crate::tr!(es: "Silencio", en: "Silence"),
            SignalState::Clipping => crate::tr!(es: "Saturación", en: "Clipping"),
            SignalState::Disconnected => crate::tr!(es: "Desconectado", en: "Disconnected"),
            SignalState::Muted => crate::tr!(es: "Silenciada", en: "Muted"),
        }
    }
}

/// Follows the level frames of one track and classifies them.
#[derive(Debug, Clone, Default)]
pub struct LevelTracker {
    last_frame_at: Option<f64>,
    quiet_since: Option<f64>,
    heard: bool,
    clips: VecDeque<f64>,
    rms: f32,
    peak: f32,
}

impl LevelTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets everything (pause clears the meters; a new device starts fresh).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Adds one fragment summary received at `at` seconds.
    pub fn push(&mut self, peak: f32, rms: f32, at: f64) {
        self.last_frame_at = Some(at);
        self.peak = peak;
        self.rms = rms;
        if amplitude_to_dbfs(rms) < SILENCE_DBFS {
            self.quiet_since.get_or_insert(at);
        } else {
            self.quiet_since = None;
            self.heard = true;
        }
        if amplitude_to_dbfs(peak) > CLIP_DBFS {
            self.clips.push_back(at);
        }
        while self
            .clips
            .front()
            .is_some_and(|t| at - *t > CLIP_WINDOW_SECS)
        {
            self.clips.pop_front();
        }
    }

    /// State at `now` seconds.
    pub fn state(&self, now: f64) -> SignalState {
        let Some(last) = self.last_frame_at else {
            return SignalState::Waiting;
        };
        if now - last > NO_PACKETS_SECS {
            return SignalState::Disconnected;
        }
        let recent_clips = self
            .clips
            .iter()
            .filter(|t| now - **t <= CLIP_WINDOW_SECS)
            .count();
        if recent_clips >= CLIP_REPEATS {
            return SignalState::Clipping;
        }
        match self.quiet_since {
            Some(since) if now - since >= SILENCE_SECS => SignalState::Silence,
            Some(_) if !self.heard => SignalState::Waiting,
            _ => SignalState::Signal,
        }
    }

    /// Last RMS in dBFS (for the "−18 dBFS" readout).
    pub fn rms_dbfs(&self) -> f32 {
        amplitude_to_dbfs(self.rms)
    }

    /// Last peak in dBFS.
    pub fn peak_dbfs(&self) -> f32 {
        amplitude_to_dbfs(self.peak)
    }

    pub fn meter_percent(&self) -> i32 {
        meter_percent(self.rms)
    }

    pub fn has_frames(&self) -> bool {
        self.last_frame_at.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amplitude: f32, freq: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| amplitude * (2.0 * std::f32::consts::PI * freq * i as f32 / 48_000.0).sin())
            .collect()
    }

    #[test]
    fn half_scale_sine_reads_minus_6_peak_and_minus_9_rms() {
        // Spec §9 (P1 · Espectro): 1 kHz at 0.5 → peak −6.02 dBFS, RMS −9.03 dBFS.
        let (peak, rms) = peak_and_rms(&sine(0.5, 1_000.0, 48_000));
        assert!((amplitude_to_dbfs(peak) + 6.02).abs() < 0.02);
        assert!((amplitude_to_dbfs(rms) + 9.03).abs() < 0.02);
    }

    #[test]
    fn dbfs_and_meter_handle_silence_and_full_scale() {
        assert_eq!(amplitude_to_dbfs(0.0), -120.0);
        assert_eq!(amplitude_to_dbfs(f32::NAN), -120.0);
        assert_eq!(meter_percent(1.0), 100);
        assert_eq!(meter_percent(0.0), 0);
        assert_eq!(meter_percent(0.031_622_8), 50, "-30 dBFS is mid-scale");
        assert_eq!(peak_and_rms(&[]), (0.0, 0.0));
    }

    #[test]
    fn speech_level_reads_as_signal() {
        let mut t = LevelTracker::new();
        assert_eq!(t.state(0.0), SignalState::Waiting);
        t.push(0.3, 0.1, 0.0);
        assert_eq!(t.state(0.1), SignalState::Signal);
    }

    #[test]
    fn silence_needs_fifteen_quiet_seconds() {
        let mut t = LevelTracker::new();
        t.push(0.3, 0.1, 0.0);
        let quiet = 0.000_5; // about −66 dBFS
        let mut at = 0.02;
        while at < 14.0 {
            t.push(quiet, quiet, at);
            at += 0.02;
        }
        assert_eq!(t.state(at), SignalState::Signal, "not yet 15 s");
        while at < 15.2 {
            t.push(quiet, quiet, at);
            at += 0.02;
        }
        assert_eq!(t.state(at), SignalState::Silence);
        t.push(0.3, 0.1, at);
        assert_eq!(t.state(at), SignalState::Signal, "speech ends silence");
    }

    #[test]
    fn repeated_peaks_above_minus_one_dbfs_are_clipping() {
        let mut t = LevelTracker::new();
        t.push(0.99, 0.5, 0.0);
        t.push(0.99, 0.5, 0.1);
        assert_eq!(
            t.state(0.1),
            SignalState::Signal,
            "two peaks are not enough"
        );
        t.push(0.99, 0.5, 0.2);
        assert_eq!(t.state(0.2), SignalState::Clipping);
        // Old peaks expire.
        t.push(0.2, 0.1, 3.0);
        assert_eq!(t.state(3.0), SignalState::Signal);
    }

    #[test]
    fn no_fragments_is_disconnected_not_silence() {
        let mut t = LevelTracker::new();
        t.push(0.0, 0.0, 1.0);
        assert_eq!(
            t.state(1.5),
            SignalState::Waiting,
            "digital silence still arrives"
        );
        assert_eq!(t.state(3.5), SignalState::Disconnected);
    }

    #[test]
    fn waveform_ring_keeps_max_abs_of_20_ms_blocks() {
        let mut ring = WaveformRing::new();
        // 19.99 ms: no block completed yet.
        ring.push(&vec![0.1; WAVE_BLOCK_SAMPLES - 1]);
        assert!(ring.is_empty());
        // The negative peak counts by its absolute value; split pushes join one block.
        ring.push(&[-0.7]);
        assert_eq!(ring.values().collect::<Vec<_>>(), vec![0.7]);
        let mut block = vec![0.2; WAVE_BLOCK_SAMPLES];
        block[300] = -0.4;
        ring.push(&block);
        assert_eq!(ring.values().collect::<Vec<_>>(), vec![0.7, 0.4]);
        // NaN and overs are tamed.
        let mut bad = vec![f32::NAN; WAVE_BLOCK_SAMPLES];
        bad[0] = 3.0;
        ring.push(&bad);
        assert_eq!(ring.values().last(), Some(1.0));
    }

    #[test]
    fn waveform_ring_holds_the_last_120_blocks_and_clears() {
        let mut ring = WaveformRing::new();
        for i in 0..200 {
            ring.push(&vec![i as f32 / 200.0; WAVE_BLOCK_SAMPLES]);
        }
        let values: Vec<f32> = ring.values().collect();
        assert_eq!(values.len(), RING_LEN);
        assert!((values[0] - 80.0 / 200.0).abs() < 1e-6, "oldest first");
        assert!((values[RING_LEN - 1] - 199.0 / 200.0).abs() < 1e-6);
        ring.push(&[0.9; 10]);
        ring.clear();
        assert!(ring.is_empty());
        // A cleared partial block does not leak into the next one.
        ring.push(&vec![0.1; WAVE_BLOCK_SAMPLES]);
        assert_eq!(ring.values().collect::<Vec<_>>(), vec![0.1]);
    }

    #[test]
    fn rms_window_reads_the_sine_rms_from_uneven_fragments() {
        // 1 kHz at 0.5 cut into fragments of uneven size (as the sound server does).
        let wave = sine(0.5, 1_000.0, 48_000);
        let sizes = [17, 960, 333, 41, 1_200, 7, 512];
        let mut window = RmsWindow::new();
        let mut start = 0;
        let mut worst_fragment = 0.0f32;
        let mut i = 0;
        while start + 1_200 < wave.len() {
            let len = sizes[i % sizes.len()];
            let (_, rms) = peak_and_rms(&wave[start..start + len]);
            worst_fragment = worst_fragment.max((amplitude_to_dbfs(rms) + 9.03).abs());
            window.push(rms, len);
            start += len;
            i += 1;
        }
        assert!(
            worst_fragment > 0.5,
            "single slices are off: {worst_fragment}"
        );
        assert!((amplitude_to_dbfs(window.rms()) + 9.03).abs() < 0.05);
        assert!(window.samples <= RMS_WINDOW_SAMPLES + 1_200);
    }

    #[test]
    fn rms_window_forgets_old_audio_and_ignores_bad_input() {
        let mut window = RmsWindow::new();
        assert_eq!(window.rms(), 0.0);
        window.push(0.5, 960);
        for _ in 0..10 {
            window.push(0.0, 960);
        }
        assert_eq!(
            window.rms(),
            0.0,
            "100 ms of silence replaced the loud block"
        );
        window.push(f32::NAN, 960);
        window.push(0.5, 0);
        assert_eq!(window.rms(), 0.0);
        window.push(0.25, 960);
        assert!(window.rms() > 0.0);
        window.clear();
        assert_eq!(window.rms(), 0.0);
    }

    #[test]
    fn meter_fraction_maps_minus_60_to_0_dbfs() {
        assert_eq!(meter_fraction(0.0), 1.0);
        assert_eq!(meter_fraction(-60.0), 0.0);
        assert_eq!(meter_fraction(-120.0), 0.0);
        assert!((meter_fraction(-30.0) - 0.5).abs() < 1e-6);
        assert_eq!(meter_fraction(f32::NAN), 0.0);
        assert_eq!(meter_fraction(6.0), 1.0);
    }

    #[test]
    fn meter_rises_at_once_and_falls_at_the_release_rate() {
        let mut m = MeterBallistics::new();
        assert_eq!(m.rms_dbfs(), METER_FLOOR_DBFS);
        m.update(0.5, 0.5, 0.02);
        assert!((m.rms_dbfs() + 6.02).abs() < 0.01);
        // Silence: −24 dB per second, never below the floor.
        m.update(0.0, 0.0, 0.5);
        assert!((m.rms_dbfs() + 18.02).abs() < 0.01, "{}", m.rms_dbfs());
        m.update(0.0, 0.0, 10.0);
        assert_eq!(m.rms_dbfs(), METER_FLOOR_DBFS);
    }

    #[test]
    fn peak_holds_then_falls() {
        let mut m = MeterBallistics::new();
        m.update(0.1, 0.5, 0.02);
        let held = m.peak_dbfs();
        assert!((held + 6.02).abs() < 0.01);
        m.update(0.1, 0.1, 1.0);
        assert_eq!(m.peak_dbfs(), held, "still within the hold time");
        m.update(0.1, 0.1, 1.0);
        // 0.5 s past the hold at 24 dB/s.
        assert!(
            (m.peak_dbfs() - (held - 12.0)).abs() < 0.01,
            "{}",
            m.peak_dbfs()
        );
        // Never below the current peak.
        m.update(0.1, 0.1, 5.0);
        assert!((m.peak_dbfs() + 20.0).abs() < 0.01);
        // A louder peak takes over at once; clear resets.
        m.update(0.1, 1.0, 0.02);
        assert!(m.peak_dbfs().abs() < 0.01);
        m.clear();
        assert_eq!(m.peak_dbfs(), METER_FLOOR_DBFS);
        m.update(f32::NAN, f32::NAN, f32::NAN);
        assert_eq!(m.rms_dbfs(), METER_FLOOR_DBFS);
    }

    #[test]
    fn tracker_reports_peak_and_rms_in_dbfs_and_clears() {
        let mut t = LevelTracker::new();
        t.push(0.5, 0.353_553_4, 0.0);
        assert!((t.peak_dbfs() + 6.02).abs() < 0.01);
        assert!((t.rms_dbfs() + 9.03).abs() < 0.01);
        t.clear();
        assert!(!t.has_frames());
    }

    #[test]
    fn silence_detection_restarts_after_a_clear() {
        // Pause clears the meters: quiet time before the pause does not count afterwards.
        let mut t = LevelTracker::new();
        t.push(0.3, 0.1, 0.0);
        let quiet = 0.000_5;
        let mut at = 0.02;
        while at < 10.0 {
            t.push(quiet, quiet, at);
            at += 0.02;
        }
        t.clear();
        while at < 20.0 {
            t.push(quiet, quiet, at);
            at += 0.02;
        }
        assert_ne!(
            t.state(at),
            SignalState::Silence,
            "only 10 s since the clear"
        );
        while at < 25.5 {
            t.push(quiet, quiet, at);
            at += 0.02;
        }
        assert_eq!(t.state(at), SignalState::Silence);
    }
}
