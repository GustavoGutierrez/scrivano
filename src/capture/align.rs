//! Track alignment on the common useful timeline (spec §4.4).
//!
//! ## Approach
//!
//! 1. **First sample.** When a fragment arrives, the capture time of its first sample is
//!    estimated as `arrival − stream latency` (PulseAudio's record latency covers the whole
//!    buffered fragment). Without timing information the fragment's own duration is used.
//!    [`estimate_first_sample_time`].
//! 2. **Anchor.** The first fragment of a segment is placed at the clock position of that
//!    time. Samples captured before the segment origin are trimmed; a track that starts
//!    later than the other simply gets a later position, and the writer pads the gap with
//!    zeros (`37 ms` apart ⇒ exactly `1 776` samples at 48 kHz).
//! 3. **Counting, not timestamps.** Later fragments continue right after the previous one
//!    (sample counting), so delivery jitter never moves audio around.
//! 4. **Drift.** The difference between the timestamp-derived position and the counted one
//!    is smoothed with an exponential average. Only when that average stays beyond
//!    [`DRIFT_THRESHOLD`] for [`DRIFT_SUSTAIN`] fragments does the timeline step by one
//!    sample per fragment (at most ~0.1 %, i.e. a very gentle resampling by sample
//!    insertion/removal) until the average is back under a third of the threshold.
//! 5. **Discontinuities.** A difference larger than [`RESYNC_SAMPLES`] on
//!    [`RESYNC_CONFIRMATIONS`] consecutive fragments (lost data, suspended device) re-anchors
//!    the timeline and is reported, so the writer zero-fills the hole and an event is kept.

use std::time::Duration;

use super::clock::{duration_to_samples, samples_to_duration, ClockPhase, UsefulClock};

/// Smoothed error (samples) that counts as drift: 30 ms at 48 kHz.
pub const DRIFT_THRESHOLD: f64 = 1_440.0;
/// Fragments the smoothed error must stay beyond the threshold (~5 s of 20 ms fragments).
pub const DRIFT_SUSTAIN: u32 = 250;
/// Weight of each new error in the moving average.
pub const DRIFT_SMOOTHING: f64 = 0.02;
/// Instant error (samples) treated as a discontinuity: 250 ms at 48 kHz.
pub const RESYNC_SAMPLES: i64 = 12_000;
/// Consecutive large errors needed before re-anchoring (one late fragment is jitter).
pub const RESYNC_CONFIRMATIONS: u32 = 3;

/// Capture time (epoch offset) of the first sample of a fragment of `len` samples that
/// arrived at `arrival`, given the stream latency when known.
pub fn estimate_first_sample_time(
    arrival: Duration,
    latency: Option<Duration>,
    len: usize,
    rate: u32,
) -> Duration {
    let back = latency.unwrap_or_else(|| samples_to_duration(len as u64, rate));
    arrival.saturating_sub(back)
}

/// Where the first fragment of a segment goes: its position and how many leading
/// samples were captured before the segment started (and must be dropped).
pub fn anchor(clock: &UsefulClock, first_sample_time: Duration) -> (u64, usize) {
    match clock.phase() {
        ClockPhase::Running { origin, base } => {
            if first_sample_time < origin {
                let early = duration_to_samples(origin - first_sample_time, clock.rate());
                (base, early as usize)
            } else {
                (clock.position_at(first_sample_time), 0)
            }
        }
        ClockPhase::Paused { cut } => (cut, 0),
        ClockPhase::NotStarted => (0, 0),
    }
}

/// What the drift tracker asks the timeline to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriftAction {
    Keep,
    /// Move the counted position by this many samples (±1).
    Step(i64),
    /// Re-anchor on the timestamp-derived position.
    Resync,
}

/// Separates sustained drift from delivery jitter (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct DriftCorrector {
    average: f64,
    beyond: u32,
    correcting: bool,
    large: u32,
}

impl DriftCorrector {
    /// Feeds `error = expected − counted` (samples) and returns the action to apply.
    pub fn observe(&mut self, error: i64) -> DriftAction {
        if error.abs() > RESYNC_SAMPLES {
            self.large += 1;
            if self.large >= RESYNC_CONFIRMATIONS {
                *self = Self::default();
                return DriftAction::Resync;
            }
            return DriftAction::Keep;
        }
        self.large = 0;
        self.average += DRIFT_SMOOTHING * (error as f64 - self.average);

        if !self.correcting {
            if self.average.abs() > DRIFT_THRESHOLD {
                self.beyond += 1;
                if self.beyond >= DRIFT_SUSTAIN {
                    self.correcting = true;
                }
            } else {
                self.beyond = 0;
            }
        }
        if !self.correcting {
            return DriftAction::Keep;
        }
        if self.average.abs() < DRIFT_THRESHOLD / 3.0 {
            self.correcting = false;
            self.beyond = 0;
            return DriftAction::Keep;
        }
        let step = if self.average > 0.0 { 1 } else { -1 };
        self.average -= step as f64;
        DriftAction::Step(step)
    }

    pub fn is_correcting(&self) -> bool {
        self.correcting
    }
}

/// Placement of one fragment on the useful timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// Position of the first kept sample.
    pub position: u64,
    /// Leading samples to drop (captured before the segment origin).
    pub trim: usize,
    /// Samples the timeline jumped when it re-anchored (positive = forward).
    pub discontinuity: Option<i64>,
}

/// Per-track position bookkeeping: anchor once per segment, then count samples.
#[derive(Debug, Clone, Default)]
pub struct TrackTimeline {
    next: Option<u64>,
    drift: DriftCorrector,
}

impl TrackTimeline {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the anchor (new segment after resume, reconnection).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Next counted position, once anchored.
    pub fn next_position(&self) -> Option<u64> {
        self.next
    }

    /// Places a fragment of `len` samples whose first sample was captured at
    /// `first_sample_time` (see [`estimate_first_sample_time`]).
    pub fn place(
        &mut self,
        clock: &UsefulClock,
        first_sample_time: Duration,
        len: usize,
    ) -> Placement {
        let (expected, trim) = anchor(clock, first_sample_time);
        let placement = match self.next {
            None => Placement {
                position: expected,
                trim,
                discontinuity: None,
            },
            Some(counted) => {
                let error = expected as i64 - counted as i64;
                match self.drift.observe(error) {
                    DriftAction::Keep => Placement {
                        position: counted,
                        trim: 0,
                        discontinuity: None,
                    },
                    DriftAction::Step(step) => Placement {
                        position: counted.saturating_add_signed(step),
                        trim: 0,
                        discontinuity: None,
                    },
                    DriftAction::Resync => Placement {
                        position: expected,
                        trim: 0,
                        discontinuity: Some(error),
                    },
                }
            }
        };
        let kept = len.saturating_sub(placement.trim) as u64;
        self.next = Some(placement.position + kept);
        placement
    }

    /// A server-side hole of `len` samples: the timeline moves on, the writer zero-fills.
    pub fn skip(&mut self, len: usize) {
        if let Some(next) = self.next.as_mut() {
            *next += len as u64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn started_clock(origin: Duration) -> UsefulClock {
        let mut clock = UsefulClock::new(RATE);
        clock.start(origin);
        clock
    }

    #[test]
    fn first_sample_time_uses_latency_or_fragment_duration() {
        assert_eq!(
            estimate_first_sample_time(ms(1_000), Some(ms(30)), 960, RATE),
            ms(970)
        );
        assert_eq!(
            estimate_first_sample_time(ms(1_000), None, 960, RATE),
            ms(980)
        );
        assert_eq!(
            estimate_first_sample_time(ms(5), Some(ms(30)), 960, RATE),
            ms(0)
        );
    }

    #[test]
    fn tracks_starting_37_ms_apart_get_sample_accurate_padding() {
        let clock = started_clock(ms(100));
        let mut mic = TrackTimeline::new();
        let mut system = TrackTimeline::new();
        let mic_first = mic.place(&clock, ms(100), 960);
        let system_first = system.place(&clock, ms(137), 960);
        assert_eq!(mic_first.position, 0);
        assert_eq!(system_first.position, 1_776, "37 ms at 48 kHz");
        // The writer zero-fills everything before a block: exactly the start difference.
        assert_eq!(system_first.position - mic_first.position, 1_776);
    }

    #[test]
    fn samples_captured_before_the_origin_are_trimmed() {
        let clock = started_clock(ms(1_000));
        let mut track = TrackTimeline::new();
        let placed = track.place(&clock, ms(990), 960);
        assert_eq!(placed.position, 0);
        assert_eq!(placed.trim, 480, "10 ms before the origin");
        assert_eq!(track.next_position(), Some(480));
    }

    #[test]
    fn jittery_delivery_keeps_counting_contiguously() {
        let clock = started_clock(ms(0));
        let mut track = TrackTimeline::new();
        let mut expected_pos = 0u64;
        for i in 0..2_000u64 {
            // True capture time i·20 ms, delivered with up to ±15 ms of jitter.
            let jitter = [0i64, 15, -12, 7, -15, 3][(i % 6) as usize];
            let t = Duration::from_millis(i * 20)
                .checked_add_signed_ms(jitter)
                .unwrap_or_default();
            let placed = track.place(&clock, t, 960);
            assert_eq!(placed.position, expected_pos, "fragment {i}");
            assert_eq!(placed.discontinuity, None);
            expected_pos += 960;
        }
    }

    #[test]
    fn sustained_drift_is_corrected_gradually() {
        // The device clock runs ~0.05 % slow: 959.5 samples arrive every 20 ms on average.
        let clock = started_clock(ms(0));
        let mut track = TrackTimeline::new();
        let mut steps = 0;
        let mut last = None;
        for i in 0..15_000u64 {
            let t = Duration::from_millis(i * 20);
            let len = if i % 2 == 0 { 959 } else { 960 };
            let placed = track.place(&clock, t, len);
            if let Some(prev_next) = last {
                let jump = placed.position as i64 - prev_next as i64;
                assert!(jump.abs() <= 1, "corrections are one sample at a time");
                if jump != 0 {
                    steps += 1;
                }
            }
            assert_eq!(placed.discontinuity, None);
            last = track.next_position();
        }
        assert!(steps > 0, "drift must be corrected");
        // After 300 s the counted timeline stays within the drift threshold.
        let expected = duration_to_samples(Duration::from_millis(15_000 * 20), RATE) as i64;
        let counted = track.next_position().unwrap_or(0) as i64;
        assert!(
            (expected - counted).abs() < (DRIFT_THRESHOLD as i64) * 2,
            "error {} samples",
            expected - counted
        );
    }

    #[test]
    fn a_large_jump_resyncs_after_confirmation_and_reports_it() {
        let clock = started_clock(ms(0));
        let mut track = TrackTimeline::new();
        for i in 0..10u64 {
            track.place(&clock, Duration::from_millis(i * 20), 960);
        }
        // Half a second of audio never arrived: the next fragments are 500 ms late.
        let mut reported = None;
        for i in 0..5u64 {
            let t = Duration::from_millis(200 + 500 + i * 20);
            let placed = track.place(&clock, t, 960);
            if placed.discontinuity.is_some() {
                reported = Some((i, placed));
                break;
            }
        }
        let (index, placed) = reported.expect("resync expected");
        assert_eq!(index as u32 + 1, RESYNC_CONFIRMATIONS);
        assert!(placed.discontinuity.unwrap_or(0) > 20_000);
        assert_eq!(
            placed.position,
            clock.position_at(Duration::from_millis(740))
        );
    }

    #[test]
    fn holes_advance_the_timeline() {
        let clock = started_clock(ms(0));
        let mut track = TrackTimeline::new();
        track.place(&clock, ms(0), 960);
        track.skip(480);
        assert_eq!(track.place(&clock, ms(30), 960).position, 1_440);
        track.reset();
        assert_eq!(track.next_position(), None);
    }

    trait AddSignedMs {
        fn checked_add_signed_ms(self, ms: i64) -> Option<Duration>;
    }

    impl AddSignedMs for Duration {
        fn checked_add_signed_ms(self, ms: i64) -> Option<Duration> {
            if ms >= 0 {
                self.checked_add(Duration::from_millis(ms as u64))
            } else {
                self.checked_sub(Duration::from_millis(ms.unsigned_abs()))
            }
        }
    }
}
