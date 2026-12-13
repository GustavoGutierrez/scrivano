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

/// Normalized sum of in-memory tracks: each track conditioned ([`TrackConditioner`]: brought
/// to the target level, cleaned up when boosted), summed and limited (the shorter tracks count as silence past their end).
pub fn mix_normalized(tracks: &[&[f32]], rate: u32) -> Vec<f32> {
    let len = tracks.iter().map(|t| t.len()).max().unwrap_or(0);
    let mut sum = vec![0.0f32; len];
    for track in tracks {
        let mut conditioner = TrackConditioner::new(track_level(track, rate), rate);
        let mut conditioned = track.to_vec();
        conditioner.process(&mut conditioned);
        for (acc, s) in sum.iter_mut().zip(&conditioned) {
            *acc += s;
        }
    }
    limit(&sum, rate)
}

/// Active speech level of an in-memory track (see [`LevelMeter`]).
pub fn track_level(samples: &[f32], rate: u32) -> Option<f32> {
    let mut meter = LevelMeter::new(rate);
    meter.push(samples);
    meter.active_level_dbfs()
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

/// A track is "boosted" (and cleaned up) when its gain is above this (dB). A track only a
/// few dB under the target (e.g. system audio) keeps its bass and quiet passages.
pub const CLEANUP_MIN_BOOST_DB: f32 = 6.0;
/// Corner of the 4th-order high-pass applied to boosted tracks (Hz): removes mains hum
/// (50/60 Hz) and rumble that the boost would otherwise make audible.
pub const CLEANUP_HIGH_PASS_HZ: f32 = 100.0;
/// The expander acts below this many dB under the track's active speech level.
pub const EXPANDER_BELOW_DB: f32 = 22.0;
/// Downward expansion ratio below the threshold.
pub const EXPANDER_RATIO: f32 = 3.0;
/// Most the expander turns a pause down (dB).
pub const EXPANDER_MAX_CUT_DB: f32 = 18.0;
/// Time constant of the expander's level envelope (s).
const EXPANDER_ENVELOPE_SECS: f32 = 0.010;
/// How fast the expander opens when speech starts (s).
const EXPANDER_OPEN_SECS: f32 = 0.002;
/// How slowly it closes after speech ends (s): no chopped word endings.
const EXPANDER_CLOSE_SECS: f32 = 0.080;

/// "Voz más clara": corner of the low shelf that trims boom/proximity effect (Hz).
pub const CLARITY_LOW_SHELF_HZ: f32 = 250.0;
/// Gain of that shelf (dB).
pub const CLARITY_LOW_SHELF_DB: f32 = -4.0;
/// Centre of the presence lift, where consonants live (Hz).
pub const CLARITY_PRESENCE_HZ: f32 = 3_000.0;
/// Gain of the presence lift (dB).
pub const CLARITY_PRESENCE_DB: f32 = 8.0;
/// Width of the presence lift (Q ≈ two octaves, roughly 1.5–5 kHz).
const CLARITY_PRESENCE_Q: f64 = 0.7;

/// Whether the user turned "Voz más clara" on (Ajustes → Audio). Process-wide because the
/// mix is written from several places (saving, recovery, the player's track copies).
static VOICE_CLARITY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Current "Voz más clara" choice.
pub fn voice_clarity() -> bool {
    VOICE_CLARITY.load(std::sync::atomic::Ordering::Relaxed)
}

/// Applies the user's "Voz más clara" choice to every mix written from now on.
pub fn set_voice_clarity(on: bool) {
    VOICE_CLARITY.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Biquad in direct form I with `f64` state (RBJ cookbook coefficients).
#[derive(Debug, Clone)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn from_raw(b: [f64; 3], a: [f64; 3]) -> Self {
        Self {
            b: [b[0] / a[0], b[1] / a[0], b[2] / a[0]],
            a: [a[1] / a[0], a[2] / a[0]],
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    fn peaking(freq: f32, gain_db: f32, q: f64, rate: u32) -> Self {
        let a = 10f64.powf(f64::from(gain_db) / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * f64::from(freq) / f64::from(rate);
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        Self::from_raw(
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        )
    }

    /// Low shelf with slope S = 1.
    fn low_shelf(freq: f32, gain_db: f32, rate: u32) -> Self {
        let a = 10f64.powf(f64::from(gain_db) / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * f64::from(freq) / f64::from(rate);
        let cos = w0.cos();
        let alpha = w0.sin() / 2.0 * std::f64::consts::SQRT_2;
        let sq = 2.0 * a.sqrt() * alpha;
        Self::from_raw(
            [
                a * ((a + 1.0) - (a - 1.0) * cos + sq),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - sq),
            ],
            [
                (a + 1.0) + (a - 1.0) * cos + sq,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - sq,
            ],
        )
    }

    fn process(&mut self, samples: &mut [f32]) {
        for s in samples {
            let x = if s.is_finite() { f64::from(*s) } else { 0.0 };
            let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
                - self.a[0] * self.y[0]
                - self.a[1] * self.y[1];
            self.x = [x, self.x[0]];
            self.y = [y, self.y[0]];
            *s = y as f32;
        }
    }
}

/// "Voz más clara": a gentle voice equalizer for dull, boomy microphones (typical of
/// headsets): a low shelf trims the boom and a broad presence lift around
/// [`CLARITY_PRESENCE_HZ`] brings the consonants forward. It cannot recover what the
/// microphone did not capture; it only rebalances what it did. Stateful, any block size.
#[derive(Debug, Clone)]
pub struct ClarityEq {
    low_shelf: Biquad,
    presence: Biquad,
}

impl ClarityEq {
    pub fn new(rate: u32) -> Self {
        Self {
            low_shelf: Biquad::low_shelf(CLARITY_LOW_SHELF_HZ, CLARITY_LOW_SHELF_DB, rate),
            presence: Biquad::peaking(
                CLARITY_PRESENCE_HZ,
                CLARITY_PRESENCE_DB,
                CLARITY_PRESENCE_Q,
                rate,
            ),
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        self.low_shelf.process(samples);
        self.presence.process(samples);
    }
}

/// Active speech level of an in-memory track as the mix will hear it: after the
/// [`ClarityEq`] when `clarity` is on.
pub fn track_level_with(samples: &[f32], rate: u32, clarity: bool) -> Option<f32> {
    if !clarity {
        return track_level(samples, rate);
    }
    let mut equalized = samples.to_vec();
    ClarityEq::new(rate).process(&mut equalized);
    track_level(&equalized, rate)
}

/// Per-track processing before the tracks are summed: the normalizing gain and, for a
/// boosted (quiet) track, a clean-up so the boost raises the voice but not the noise:
///
/// * a 4th-order high-pass at [`CLEANUP_HIGH_PASS_HZ`] (hum and rumble), and
/// * a gentle downward expander keyed on the track's own speech level: in pauses (more
///   than [`EXPANDER_BELOW_DB`] under the speech level) the hiss is turned down by up to
///   [`EXPANDER_MAX_CUT_DB`]; speech is untouched.
///
/// A track whose level is unknown passes unchanged; a track that is not boosted only
/// gets its gain (a loud system track keeps its bass and its quiet passages).
/// Stateful: feed the track in order, in any block size.
#[derive(Debug, Clone)]
pub struct TrackConditioner {
    clarity: Option<ClarityEq>,
    gain: f32,
    high_pass: Option<[HighPass; 2]>,
    expander: Option<Expander>,
}

impl TrackConditioner {
    /// Conditioner for a track whose active speech level is `level_dbfs`.
    pub fn new(level_dbfs: Option<f32>, rate: u32) -> Self {
        Self::with_clarity(level_dbfs, rate, false)
    }

    /// Same, with the [`ClarityEq`] first when `clarity` is on (then `level_dbfs` must be
    /// measured after it: [`track_level_with`]).
    pub fn with_clarity(level_dbfs: Option<f32>, rate: u32, clarity: bool) -> Self {
        let gain = gain_for(level_dbfs);
        let boosted = level_dbfs
            .filter(|l| l.is_finite())
            .filter(|_| 20.0 * gain.log10() > CLEANUP_MIN_BOOST_DB);
        Self {
            clarity: clarity.then(|| ClarityEq::new(rate)),
            gain,
            high_pass: boosted.map(|_| {
                [
                    HighPass::new(CLEANUP_HIGH_PASS_HZ, rate),
                    HighPass::new(CLEANUP_HIGH_PASS_HZ, rate),
                ]
            }),
            expander: boosted.map(|level| Expander::new(level - EXPANDER_BELOW_DB, rate)),
        }
    }

    /// Processes `samples` in place.
    pub fn process(&mut self, samples: &mut [f32]) {
        if let Some(eq) = &mut self.clarity {
            eq.process(samples);
        }
        if let Some(filters) = &mut self.high_pass {
            for filter in filters.iter_mut() {
                filter.process(samples);
            }
        }
        if let Some(expander) = &mut self.expander {
            expander.process(samples);
        }
        if self.gain != 1.0 {
            for s in samples.iter_mut() {
                *s *= self.gain;
            }
        }
    }
}

/// Downward expander (see [`TrackConditioner`]).
#[derive(Debug, Clone)]
struct Expander {
    threshold_dbfs: f32,
    envelope: f32,
    envelope_k: f32,
    gain: f32,
    open_k: f32,
    close_k: f32,
}

impl Expander {
    fn new(threshold_dbfs: f32, rate: u32) -> Self {
        let k = |secs: f32| 1.0 - (-1.0 / (rate as f32 * secs)).exp();
        Self {
            threshold_dbfs,
            // Start "open" so the first syllable is never cut.
            envelope: db_to_gain(threshold_dbfs).powi(2),
            envelope_k: k(EXPANDER_ENVELOPE_SECS),
            gain: 1.0,
            open_k: k(EXPANDER_OPEN_SECS),
            close_k: k(EXPANDER_CLOSE_SECS),
        }
    }

    fn process(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            let x = if s.is_finite() { *s } else { 0.0 };
            self.envelope += (x * x - self.envelope) * self.envelope_k;
            let level_db = 10.0 * (self.envelope + 1e-20).log10();
            let below = self.threshold_dbfs - level_db;
            let target = if below > 0.0 {
                db_to_gain(-(below * (EXPANDER_RATIO - 1.0)).min(EXPANDER_MAX_CUT_DB))
            } else {
                1.0
            };
            let k = if target > self.gain {
                self.open_k
            } else {
                self.close_k
            };
            self.gain += (target - self.gain) * k;
            *s = x * self.gain;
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

    /// A quiet mic: speech at −40 dBFS between pauses of 60 Hz hum + hiss at −70 dBFS.
    fn quiet_mic_with_hum() -> (Vec<f32>, std::ops::Range<usize>, std::ops::Range<usize>) {
        let pause = |secs| {
            let hum = tone(-72.0, secs, 60.0, RATE);
            let hiss = noise(-76.0, secs, RATE);
            hum.iter()
                .zip(&hiss)
                .map(|(a, b)| a + b)
                .collect::<Vec<f32>>()
        };
        let mut track = pause(2.0);
        let speech_start = track.len();
        track.extend(tone(-40.0, 2.0, 220.0, RATE));
        let speech_end = track.len();
        track.extend(pause(2.0));
        let n = RATE as usize;
        // Measure away from the edges (envelope and filter settling).
        (
            track,
            (speech_start + n / 4)..(speech_end - n / 4),
            (speech_end + n / 2)..(speech_end + 3 * n / 2),
        )
    }

    fn conditioned(track: &[f32], block: usize) -> Vec<f32> {
        let mut meter = LevelMeter::new(RATE);
        meter.push(track);
        let mut conditioner = TrackConditioner::new(meter.active_level_dbfs(), RATE);
        let mut out = track.to_vec();
        for chunk in out.chunks_mut(block) {
            conditioner.process(chunk);
        }
        out
    }

    #[test]
    fn boosted_track_keeps_speech_level_but_not_the_hum_and_hiss_of_its_pauses() {
        let (track, speech, pause) = quiet_mic_with_hum();
        let plain_gain = track_gain(&track, RATE);
        let out = conditioned(&track, 4_801);
        // Speech reaches the target as before.
        let speech_db = rms_dbfs(&out[speech.clone()]);
        assert!((speech_db - TARGET_DBFS).abs() < 1.0, "speech {speech_db}");
        // The pause is far quieter than with a plain gain (which raised it by 20 dB).
        let gained_pause: Vec<f32> = track[pause.clone()]
            .iter()
            .map(|s| s * plain_gain)
            .collect();
        let plain_db = rms_dbfs(&gained_pause);
        let pause_db = rms_dbfs(&out[pause]);
        assert!(
            pause_db < plain_db - 15.0,
            "pause {pause_db} vs gain only {plain_db}"
        );
        assert!(pause_db < -65.0, "pause {pause_db}");
    }

    #[test]
    fn boosted_track_loses_its_mains_hum_even_while_speaking() {
        let mut track = tone(-40.0, 3.0, 220.0, RATE);
        let hum = tone(-50.0, 3.0, 60.0, RATE);
        for (s, h) in track.iter_mut().zip(&hum) {
            *s += h;
        }
        let out = conditioned(&track, 1_000);
        let n = RATE as usize;
        let gain = track_gain(&track, RATE);
        let speech_db = rms_dbfs(&out[n..2 * n]);
        // RMS at 60 Hz over exactly 60 cycles (I/Q, so the filter's phase shift is ignored;
        // the 220 Hz tone is orthogonal over a whole second).
        let hum_in_out = {
            let w = 2.0 * std::f32::consts::PI * 60.0 / RATE as f32;
            let (mut i, mut q) = (0.0f64, 0.0f64);
            for (k, s) in out[n..2 * n].iter().enumerate() {
                i += f64::from(s * (w * k as f32).cos());
                q += f64::from(s * (w * k as f32).sin());
            }
            let amplitude = 2.0 * (i * i + q * q).sqrt() / n as f64;
            amplitude_to_dbfs(amplitude as f32 / std::f32::consts::SQRT_2)
        };
        let hum_with_gain_only = -50.0 + 20.0 * gain.log10();
        assert!(
            hum_in_out < hum_with_gain_only - 15.0,
            "hum {hum_in_out} vs {hum_with_gain_only}"
        );
        assert!((speech_db - TARGET_DBFS).abs() < 1.5, "speech {speech_db}");
    }

    #[test]
    fn unboosted_track_keeps_its_bass_and_its_quiet_parts() {
        // A loud system track (music with 60 Hz bass, quiet passage) is not filtered.
        let mut track = tone(-20.0, 2.0, 60.0, RATE);
        track.extend(tone(-38.0, 2.0, 220.0, RATE));
        let out = conditioned(&track, 2_048);
        let n = RATE as usize;
        let bass = rms_dbfs(&out[n / 2..3 * n / 2]);
        let gain_db = 20.0 * track_gain(&track, RATE).log10();
        assert!((bass - (-20.0 + gain_db)).abs() < 1.0, "bass {bass}");
    }

    #[test]
    fn conditioning_is_the_same_whatever_the_block_size() {
        let (track, _, _) = quiet_mic_with_hum();
        let a = conditioned(&track, 480);
        let b = conditioned(&track, 48_000);
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5));
    }

    fn steady_gain_db(eq: &mut ClarityEq, freq: f32) -> f32 {
        let input = tone(-30.0, 1.0, freq, RATE);
        let mut out = input.clone();
        eq.process(&mut out);
        let half = RATE as usize / 2;
        rms_dbfs(&out[half..]) - rms_dbfs(&input[half..])
    }

    #[test]
    fn clarity_eq_lifts_presence_and_trims_boom() {
        let presence = steady_gain_db(&mut ClarityEq::new(RATE), CLARITY_PRESENCE_HZ);
        assert!(
            (presence - CLARITY_PRESENCE_DB).abs() < 1.0,
            "presence {presence}"
        );
        let boom = steady_gain_db(&mut ClarityEq::new(RATE), 120.0);
        assert!(
            boom < -2.5 && boom > CLARITY_LOW_SHELF_DB - 1.0,
            "boom {boom}"
        );
        let body = steady_gain_db(&mut ClarityEq::new(RATE), 800.0);
        assert!(body.abs() < 2.5, "body {body}");
        let air = steady_gain_db(&mut ClarityEq::new(RATE), 12_000.0);
        assert!(
            air < 3.0,
            "air {air}: hiss above the voice must not be lifted much"
        );
    }

    #[test]
    fn clarity_track_still_reaches_the_target_level() {
        let (track, speech, _) = quiet_mic_with_hum();
        let level = track_level_with(&track, RATE, true);
        let mut conditioner = TrackConditioner::with_clarity(level, RATE, true);
        let mut out = track.clone();
        for chunk in out.chunks_mut(3_000) {
            conditioner.process(chunk);
        }
        let speech_db = rms_dbfs(&out[speech]);
        assert!((speech_db - TARGET_DBFS).abs() < 1.0, "speech {speech_db}");
    }

    #[test]
    fn clarity_off_is_exactly_the_plain_conditioner() {
        let (track, _, _) = quiet_mic_with_hum();
        let level = track_level(&track, RATE);
        assert_eq!(track_level_with(&track, RATE, false), level);
        let mut a = track.clone();
        let mut b = track.clone();
        TrackConditioner::new(level, RATE).process(&mut a);
        TrackConditioner::with_clarity(level, RATE, false).process(&mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn clarity_is_the_same_whatever_the_block_size() {
        let (track, _, _) = quiet_mic_with_hum();
        let level = track_level_with(&track, RATE, true);
        let run = |block: usize| {
            let mut c = TrackConditioner::with_clarity(level, RATE, true);
            let mut out = track.clone();
            for chunk in out.chunks_mut(block) {
                c.process(chunk);
            }
            out
        };
        let (a, b) = (run(511), run(48_000));
        assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-5));
    }

    #[test]
    fn unknown_level_leaves_the_track_untouched() {
        let hiss = noise(-60.0, 2.0, RATE);
        let mut out = hiss.clone();
        TrackConditioner::new(None, RATE).process(&mut out);
        assert_eq!(out, hiss);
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
