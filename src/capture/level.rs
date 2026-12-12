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
            SignalState::Waiting => "Esperando sonido",
            SignalState::Signal => "Señal detectada",
            SignalState::Silence => "Silencio",
            SignalState::Clipping => "Saturación",
            SignalState::Disconnected => "Desconectado",
            SignalState::Muted => "Silenciada",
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
    ring: VecDeque<f32>,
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
        self.ring.push_back(peak);
        while self.ring.len() > RING_LEN {
            self.ring.pop_front();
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

    pub fn meter_percent(&self) -> i32 {
        meter_percent(self.rms)
    }

    /// Recent peaks, oldest first (live waveform).
    pub fn peaks(&self) -> impl Iterator<Item = f32> + '_ {
        self.ring.iter().copied()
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
    fn ring_keeps_the_last_120_peaks_and_clear_resets() {
        let mut t = LevelTracker::new();
        for i in 0..200 {
            t.push(i as f32 / 200.0, 0.1, i as f64 * 0.02);
        }
        let peaks: Vec<f32> = t.peaks().collect();
        assert_eq!(peaks.len(), RING_LEN);
        assert!((peaks[0] - 80.0 / 200.0).abs() < 1e-6);
        t.clear();
        assert!(!t.has_frames());
        assert_eq!(t.peaks().count(), 0);
    }
}
