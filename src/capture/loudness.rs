//! Level normalization of the tracks for listening and for Whisper.
//!
//! The raw per-track WAV parts are never changed (they are the evidence of what was
//! recorded). What is built from them goes through here:
//!
//! * [`LevelMeter`] estimates the *active speech level* of a track: the RMS of the 20 ms
//!   frames above an absolute gate ([`GATE_DBFS`]) and a relative gate
//!   ([`RELATIVE_GATE_DB`] below the gated mean), so pauses and background hiss do not
//!   drag the estimate down.
//! * [`gain_for`] turns that level into the gain that brings it to [`TARGET_DBFS`],
//!   clamped to [`MAX_CUT_DB`]..=[`MAX_BOOST_DB`]. A track without enough active frames
//!   (silence, hiss only) keeps unity gain: silence is never amplified into noise.
//! * [`PeakLimiter`] keeps the sum below [`CEILING_DBFS`] with a short look-ahead and a
//!   smoothed gain, so loud moments are turned down instead of hard-clipped.
//! * [`HighPass`] removes rumble below ~80 Hz before Whisper.

use std::collections::VecDeque;

use super::level::amplitude_to_dbfs;

/// Active speech level every track is brought to (dBFS RMS).
pub const TARGET_DBFS: f32 = -20.0;
/// Largest boost applied to a quiet track (dB).
pub const MAX_BOOST_DB: f32 = 24.0;
/// Largest cut applied to a loud track (dB).
pub const MAX_CUT_DB: f32 = -12.0;
/// 20 ms frames quieter than this (dBFS RMS) are never speech.
pub const GATE_DBFS: f32 = -50.0;
/// Frames this far below the mean of the gated frames are pauses, not speech (dB).
pub const RELATIVE_GATE_DB: f32 = -15.0;
/// Below this much active audio the level is unknown and the gain stays at 1 (s).
pub const MIN_ACTIVE_SECS: f32 = 0.4;
/// Highest peak the limiter lets through (dBFS).
pub const CEILING_DBFS: f32 = -1.0;
/// Look-ahead of the limiter (s).
pub const LIMITER_LOOKAHEAD_SECS: f32 = 0.002;
/// Time constant of the limiter's recovery (s).
pub const LIMITER_RELEASE_SECS: f32 = 0.08;
/// Corner of the high-pass applied to Whisper's input (Hz).
pub const HIGH_PASS_HZ: f32 = 80.0;

/// Linear amplitude of a level in dB.
pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Linear ceiling of the limiter.
pub fn ceiling() -> f32 {
    db_to_gain(CEILING_DBFS)
}

/// Active speech level of a track, fed in order and in any block size.
#[derive(Debug, Clone)]
pub struct LevelMeter {
    frame_len: usize,
    sum: f64,
    count: usize,
    /// Mean square of every complete frame.
    frames: Vec<f32>,
}

impl LevelMeter {
    /// Meter for audio at `rate` Hz (20 ms frames).
    pub fn new(rate: u32) -> Self {
        Self {
            frame_len: (rate / 50).max(1) as usize,
            sum: 0.0,
            count: 0,
            frames: Vec::new(),
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        for &s in samples {
            let s = if s.is_finite() { f64::from(s) } else { 0.0 };
            self.sum += s * s;
            self.count += 1;
            if self.count == self.frame_len {
                self.frames.push((self.sum / self.frame_len as f64) as f32);
                self.sum = 0.0;
                self.count = 0;
            }
        }
    }

    /// RMS (dBFS) of the active frames, or `None` when there is too little speech to
    /// tell (silence or background noise only).
    pub fn active_level_dbfs(&self) -> Option<f32> {
        let gate = db_to_gain(GATE_DBFS).powi(2);
        let loud: Vec<f32> = self.frames.iter().copied().filter(|e| *e > gate).collect();
        if loud.is_empty() {
            return None;
        }
        let mean = loud.iter().map(|e| f64::from(*e)).sum::<f64>() / loud.len() as f64;
        let relative = (mean as f32) * db_to_gain(RELATIVE_GATE_DB).powi(2);
        let active: Vec<f32> = loud.into_iter().filter(|e| *e > relative).collect();
        let min_frames = (MIN_ACTIVE_SECS * 50.0).ceil() as usize;
        if active.len() < min_frames {
            return None;
        }
        let mean = active.iter().map(|e| f64::from(*e)).sum::<f64>() / active.len() as f64;
        Some(amplitude_to_dbfs(mean.sqrt() as f32))
    }
}

/// Linear gain that brings a track whose active level is `level_dbfs` to
/// [`TARGET_DBFS`], clamped; unity when the level is unknown.
pub fn gain_for(level_dbfs: Option<f32>) -> f32 {
    match level_dbfs {
        Some(level) if level.is_finite() => {
            db_to_gain((TARGET_DBFS - level).clamp(MAX_CUT_DB, MAX_BOOST_DB))
        }
        _ => 1.0,
    }
}

/// Look-ahead peak limiter.
///
/// The gain each sample needs (`ceiling / |x|`, at most 1) goes through a sliding minimum
/// over the look-ahead window, a release that only lets the gain rise slowly, and a box
/// filter of the same length. Every value averaged for a sample is at most the gain that
/// sample needs, so the output never exceeds the ceiling, and the gain moves smoothly
/// (no hard clipping). Output is delayed by [`PeakLimiter::latency`] samples.
#[derive(Debug, Clone)]
pub struct PeakLimiter {
    window: usize,
    ceiling: f32,
    release: f32,
    /// Input samples not yet output.
    delay: VecDeque<f32>,
    /// (index, needed gain) increasing in gain: sliding minimum.
    minima: VecDeque<(u64, f32)>,
    /// Last `window` released gains, and their sum.
    smooth: VecDeque<f32>,
    smooth_sum: f64,
    released: f32,
    index: u64,
}

impl PeakLimiter {
    pub fn new(rate: u32) -> Self {
        let window = ((rate as f32 * LIMITER_LOOKAHEAD_SECS).round() as usize).max(1);
        let release = 1.0 - (-1.0 / (rate as f32 * LIMITER_RELEASE_SECS)).exp();
        let mut delay = VecDeque::with_capacity(window);
        delay.extend(std::iter::repeat_n(0.0, window - 1));
        let mut smooth = VecDeque::with_capacity(window);
        smooth.extend(std::iter::repeat_n(1.0, window));
        Self {
            window,
            ceiling: ceiling(),
            release,
            delay,
            minima: VecDeque::new(),
            smooth,
            smooth_sum: window as f64,
            released: 1.0,
            index: 0,
        }
    }

    /// Samples of delay between input and output.
    pub fn latency(&self) -> usize {
        self.window - 1
    }

    /// Appends one limited (delayed) output sample per input sample to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        out.reserve(input.len());
        for &x in input {
            let x = if x.is_finite() { x } else { 0.0 };
            let needed = if x.abs() > self.ceiling {
                self.ceiling / x.abs()
            } else {
                1.0
            };
            while self.minima.back().is_some_and(|(_, g)| *g >= needed) {
                self.minima.pop_back();
            }
            self.minima.push_back((self.index, needed));
            let oldest = (self.index + 1).saturating_sub(self.window as u64);
            while self.minima.front().is_some_and(|(i, _)| *i < oldest) {
                self.minima.pop_front();
            }
            let held = self.minima.front().map_or(1.0, |(_, g)| *g);
            self.released = (self.released + (1.0 - self.released) * self.release).min(held);
            if let Some(gone) = self.smooth.pop_front() {
                self.smooth_sum -= f64::from(gone);
            }
            self.smooth.push_back(self.released);
            self.smooth_sum += f64::from(self.released);
            let gain = (self.smooth_sum / self.window as f64) as f32;

            self.delay.push_back(x);
            let delayed = self.delay.pop_front().unwrap_or(0.0);
            let y = delayed * gain;
            // Guards against rounding in the running sum only.
            out.push(y.clamp(-self.ceiling, self.ceiling));
            self.index += 1;
        }
    }

    /// Pushes the samples still inside the look-ahead out (followed by silence).
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        let zeros = vec![0.0; self.latency()];
        self.process(&zeros, out);
    }
}

/// Limits a whole in-memory signal (same length, no delay).
pub fn limit(samples: &[f32], rate: u32) -> Vec<f32> {
    let mut limiter = PeakLimiter::new(rate);
    let mut out = Vec::with_capacity(samples.len() + limiter.latency());
    limiter.process(samples, &mut out);
    limiter.flush(&mut out);
    out.drain(..limiter.latency().min(out.len()));
    out.truncate(samples.len());
    out
}

/// Gain that normalizes `samples` (measured at `rate` Hz).
pub fn track_gain(samples: &[f32], rate: u32) -> f32 {
    let mut meter = LevelMeter::new(rate);
    meter.push(samples);
    gain_for(meter.active_level_dbfs())
}

/// Normalized sum of in-memory tracks: each track brought to the target level, summed and
/// limited (the shorter tracks count as silence past their end).
pub fn mix_normalized(tracks: &[&[f32]], rate: u32) -> Vec<f32> {
    let gains: Vec<f32> = tracks.iter().map(|t| track_gain(t, rate)).collect();
    let len = tracks.iter().map(|t| t.len()).max().unwrap_or(0);
    let mut sum = vec![0.0f32; len];
    for (track, gain) in tracks.iter().zip(&gains) {
        for (acc, s) in sum.iter_mut().zip(track.iter()) {
            *acc += s * gain;
        }
    }
    limit(&sum, rate)
}

/// Second-order Butterworth high-pass (direct form I).
#[derive(Debug, Clone)]
pub struct HighPass {
    b: [f32; 3],
    a: [f32; 2],
    x: [f32; 2],
    y: [f32; 2],
}

impl HighPass {
    pub fn new(cutoff_hz: f32, rate: u32) -> Self {
        let w0 = 2.0 * std::f32::consts::PI * cutoff_hz / rate as f32;
        let alpha = w0.sin() / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let cos = w0.cos();
        let a0 = 1.0 + alpha;
        Self {
            b: [
                (1.0 + cos) / 2.0 / a0,
                -(1.0 + cos) / a0,
                (1.0 + cos) / 2.0 / a0,
            ],
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        for s in samples {
            let x = if s.is_finite() { *s } else { 0.0 };
            let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
                - self.a[0] * self.y[0]
                - self.a[1] * self.y[1];
            self.x = [x, self.x[0]];
            self.y = [y, self.y[0]];
            *s = y;
        }
    }
}

/// What Whisper receives from a track: rumble removed (high-pass at [`HIGH_PASS_HZ`]),
/// speech brought to the target level and peaks limited. No denoising.
pub fn prepare_for_whisper(samples: &mut Vec<f32>, rate: u32) {
    if samples.is_empty() {
        return;
    }
    HighPass::new(HIGH_PASS_HZ, rate).process(samples);
    let gain = track_gain(samples, rate);
    for s in samples.iter_mut() {
        *s *= gain;
    }
    *samples = limit(samples, rate);
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// A 220 Hz tone at `dbfs` RMS for `secs` seconds.
    fn tone(dbfs: f32, secs: f32, freq: f32, rate: u32) -> Vec<f32> {
        let amp = db_to_gain(dbfs) * std::f32::consts::SQRT_2;
        let n = (secs * rate as f32) as usize;
        (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    /// Deterministic white-ish noise at `dbfs` RMS.
    fn noise(dbfs: f32, secs: f32, rate: u32) -> Vec<f32> {
        let mut state = 0x1234_5678u32;
        let amp = db_to_gain(dbfs) * 3f32.sqrt();
        (0..(secs * rate as f32) as usize)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                amp * ((state as f32 / u32::MAX as f32) * 2.0 - 1.0)
            })
            .collect()
    }

    fn rms_dbfs(samples: &[f32]) -> f32 {
        let (_, rms) = super::super::level::peak_and_rms(samples);
        amplitude_to_dbfs(rms)
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn active_level_ignores_pauses_and_background_hiss() {
        // 2 s of speech at −40 dBFS, 4 s of hiss at −60 dBFS around it.
        let mut track = noise(-60.0, 2.0, RATE);
        track.extend(tone(-40.0, 2.0, 220.0, RATE));
        track.extend(noise(-60.0, 2.0, RATE));
        let mut meter = LevelMeter::new(RATE);
        for block in track.chunks(777) {
            meter.push(block);
        }
        let level = meter.active_level_dbfs().expect("speech found");
        assert!((level + 40.0).abs() < 0.5, "level {level}");
    }

    #[test]
    fn silence_and_hiss_have_no_level_and_keep_unity_gain() {
        let mut meter = LevelMeter::new(RATE);
        meter.push(&noise(-60.0, 5.0, RATE));
        meter.push(&vec![0.0; RATE as usize]);
        assert_eq!(meter.active_level_dbfs(), None);
        assert_eq!(gain_for(None), 1.0);
        // A blip shorter than the minimum active time is not speech either.
        let mut meter = LevelMeter::new(RATE);
        meter.push(&tone(-30.0, 0.1, 220.0, RATE));
        assert_eq!(meter.active_level_dbfs(), None);
    }

    #[test]
    fn gain_reaches_the_target_and_is_clamped() {
        assert!((gain_for(Some(-32.0)) - db_to_gain(12.0)).abs() < 1e-4);
        assert!((gain_for(Some(-14.0)) - db_to_gain(-6.0)).abs() < 1e-4);
        assert!((gain_for(Some(-70.0)) - db_to_gain(MAX_BOOST_DB)).abs() < 1e-3);
        assert!((gain_for(Some(0.0)) - db_to_gain(MAX_CUT_DB)).abs() < 1e-4);
        assert_eq!(gain_for(Some(f32::NAN)), 1.0);
    }

    #[test]
    fn limiter_never_exceeds_the_ceiling_and_keeps_quiet_audio_untouched() {
        let mut loud = tone(0.0, 0.5, 220.0, RATE); // peaks at +3 dBFS
        loud.extend(tone(-20.0, 0.5, 220.0, RATE));
        let out = limit(&loud, RATE);
        assert_eq!(out.len(), loud.len());
        assert!(peak(&out) <= ceiling() + 1e-6, "peak {}", peak(&out));
        // Once released, quiet audio passes unchanged (same timing: no delay left).
        let tail = RATE as usize - 2_000;
        for i in tail..loud.len() {
            assert!((out[i] - loud[i]).abs() < 1e-3, "sample {i}");
        }
    }

    #[test]
    fn limiter_turns_peaks_down_instead_of_clipping_them() {
        // A clipped sine has flat tops; a limited one stays a sine (smooth gain).
        let input = tone(6.0, 0.2, 100.0, RATE);
        let out = limit(&input, RATE);
        let flat = out
            .windows(2)
            .filter(|w| w[0].abs() > 0.85 && (w[0] - w[1]).abs() < 1e-7)
            .count();
        assert!(flat < 5, "flat-topped samples: {flat}");
        assert!(peak(&out) <= ceiling() + 1e-6);
        assert!(peak(&out) > 0.8, "still loud");
    }

    #[test]
    fn quiet_mic_and_loud_system_both_reach_the_target_in_the_mix() {
        // The user's case: mic speech ~ −42 dBFS, system ~ −14 dBFS, taking turns.
        let gap = |secs: f32| vec![0.0f32; (secs * RATE as f32) as usize];
        let mut mic = tone(-42.0, 2.0, 220.0, RATE);
        mic.extend(gap(2.0));
        let mut system = gap(2.0);
        system.extend(tone(-14.0, 2.0, 330.0, RATE));
        let mix = mix_normalized(&[&mic, &system], RATE);
        assert_eq!(mix.len(), mic.len().max(system.len()));
        let half = 2 * RATE as usize;
        let mic_part = rms_dbfs(&mix[2_000..half - 2_000]);
        let system_part = rms_dbfs(&mix[half + 2_000..2 * half - 2_000]);
        assert!((mic_part - TARGET_DBFS).abs() < 3.0, "mic {mic_part}");
        assert!(
            (system_part - TARGET_DBFS).abs() < 3.0,
            "system {system_part}"
        );
        assert!(peak(&mix) <= ceiling() + 1e-6);
    }

    #[test]
    fn a_silent_track_is_not_amplified_into_noise() {
        let speech = tone(-20.0, 3.0, 220.0, RATE);
        let hiss = noise(-62.0, 3.0, RATE);
        let mix = mix_normalized(&[&speech, &hiss], RATE);
        let alone = mix_normalized(&[&hiss], RATE);
        assert!(
            rms_dbfs(&alone) < -60.0,
            "hiss stays hiss: {}",
            rms_dbfs(&alone)
        );
        assert!((rms_dbfs(&mix) - TARGET_DBFS).abs() < 1.0);
    }

    #[test]
    fn a_very_quiet_track_is_boosted_at_most_by_the_clamp() {
        let track = tone(-60.0, 2.0, 220.0, RATE);
        // −60 dBFS is below the gate: unknown level, unity gain.
        assert_eq!(track_gain(&track, RATE), 1.0);
        let track = tone(-48.0, 2.0, 220.0, RATE);
        let gain = track_gain(&track, RATE);
        assert!(
            (gain - db_to_gain(MAX_BOOST_DB)).abs() < 1e-3,
            "gain {gain}"
        );
    }

    #[test]
    fn high_pass_removes_rumble_and_keeps_the_voice_band() {
        let rate = 16_000;
        let mut rumble = tone(-20.0, 1.0, 30.0, rate);
        let mut voice = tone(-20.0, 1.0, 300.0, rate);
        HighPass::new(HIGH_PASS_HZ, rate).process(&mut rumble);
        HighPass::new(HIGH_PASS_HZ, rate).process(&mut voice);
        let settled = rate as usize / 2..;
        assert!(rms_dbfs(&rumble[settled.clone()]) < -35.0);
        assert!((rms_dbfs(&voice[settled]) + 20.0).abs() < 0.5);
    }

    #[test]
    fn whisper_input_is_level_normalized_and_limited() {
        let rate = 16_000;
        let mut quiet = tone(-44.0, 3.0, 300.0, rate);
        prepare_for_whisper(&mut quiet, rate);
        assert_eq!(quiet.len(), 3 * rate as usize);
        let level = rms_dbfs(&quiet[rate as usize..]);
        assert!((level - TARGET_DBFS).abs() < 1.0, "level {level}");
        assert!(peak(&quiet) <= ceiling() + 1e-6);
        let mut empty: Vec<f32> = Vec::new();
        prepare_for_whisper(&mut empty, rate);
        assert!(empty.is_empty());
    }
}
