//! Useful-time clock shared by both tracks (spec §4.5).
//!
//! The session timeline counts only recorded ("useful") samples. Wall-clock time is
//! measured from the engine epoch (a monotonic `Instant`, passed in as a `Duration` so the
//! maths stays pure). Each run between a start/resume and the next pause is a *segment*:
//!
//! * segment origin `o` — epoch offset where it started,
//! * segment base `b` — useful samples recorded before it.
//!
//! A sample captured at epoch offset `t` inside the segment lands at `b + (t - o) · rate`.
//! Pausing fixes a common cut `c = b + (now - o) · rate`; both tracks drop every sample at
//! or after `c`. Resuming opens a new segment with origin `now` and base `c`, so paused
//! audio never reaches the files and the UI timer freezes while paused.

use std::time::Duration;

/// Converts a duration to samples at `rate` (rounded to the nearest sample).
pub fn duration_to_samples(d: Duration, rate: u32) -> u64 {
    let nanos = d.as_nanos();
    ((nanos * u128::from(rate) + 500_000_000) / 1_000_000_000) as u64
}

/// Converts samples at `rate` to a duration.
pub fn samples_to_duration(samples: u64, rate: u32) -> Duration {
    if rate == 0 {
        return Duration::ZERO;
    }
    Duration::from_nanos((u128::from(samples) * 1_000_000_000 / u128::from(rate)) as u64)
}

/// Run state of the useful clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockPhase {
    /// Created but not started (sources still opening).
    NotStarted,
    /// Recording: segment origin and base.
    Running { origin: Duration, base: u64 },
    /// Paused at the common cut.
    Paused { cut: u64 },
}

/// The shared useful-time clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsefulClock {
    rate: u32,
    phase: ClockPhase,
    /// Bumped on every phase change so capture threads notice cheaply.
    generation: u64,
}

impl UsefulClock {
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            phase: ClockPhase::NotStarted,
            generation: 0,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn phase(&self) -> ClockPhase {
        self.phase
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_started(&self) -> bool {
        self.phase != ClockPhase::NotStarted
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.phase, ClockPhase::Paused { .. })
    }

    /// Starts the first segment at `now`. No-op once started.
    pub fn start(&mut self, now: Duration) {
        if self.phase == ClockPhase::NotStarted {
            self.phase = ClockPhase::Running {
                origin: now,
                base: 0,
            };
            self.generation += 1;
        }
    }

    /// Pauses at `now` and returns the common cut (no-op while not running).
    pub fn pause(&mut self, now: Duration) -> Option<u64> {
        match self.phase {
            ClockPhase::Running { .. } => {
                let cut = self.position_at(now);
                self.phase = ClockPhase::Paused { cut };
                self.generation += 1;
                Some(cut)
            }
            _ => None,
        }
    }

    /// Resumes at `now`: new origin, base = useful samples so far. No-op unless paused.
    pub fn resume(&mut self, now: Duration) -> bool {
        match self.phase {
            ClockPhase::Paused { cut } => {
                self.phase = ClockPhase::Running {
                    origin: now,
                    base: cut,
                };
                self.generation += 1;
                true
            }
            _ => false,
        }
    }

    /// Useful position (samples) of a sample captured at epoch offset `t`.
    /// Before the segment origin it clamps to the base; while paused it is the cut.
    pub fn position_at(&self, t: Duration) -> u64 {
        match self.phase {
            ClockPhase::NotStarted => 0,
            ClockPhase::Paused { cut } => cut,
            ClockPhase::Running { origin, base } => {
                base + duration_to_samples(t.saturating_sub(origin), self.rate)
            }
        }
    }

    /// Useful time in seconds at `now` (what the "Grabando hh:mm:ss" timer shows).
    pub fn useful_secs(&self, now: Duration) -> f64 {
        self.position_at(now) as f64 / f64::from(self.rate.max(1))
    }

    /// Exclusive upper bound for admitted samples (`Some(cut)` while paused).
    pub fn admission_limit(&self) -> Option<u64> {
        match self.phase {
            ClockPhase::Paused { cut } => Some(cut),
            ClockPhase::NotStarted => Some(0),
            ClockPhase::Running { .. } => None,
        }
    }
}

/// How many of `len` samples starting at `position` may be kept under `limit`
/// (`None` = no limit). Samples at or after the cut are dropped.
pub fn admitted_len(position: u64, len: usize, limit: Option<u64>) -> usize {
    match limit {
        None => len,
        Some(limit) if position >= limit => 0,
        Some(limit) => len.min((limit - position) as usize),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn duration_sample_conversions_are_exact_for_whole_milliseconds() {
        assert_eq!(duration_to_samples(ms(37), RATE), 1_776);
        assert_eq!(
            duration_to_samples(Duration::from_secs(60), RATE),
            2_880_000
        );
        assert_eq!(samples_to_duration(48_000, RATE), Duration::from_secs(1));
        assert_eq!(samples_to_duration(10, 0), Duration::ZERO);
    }

    #[test]
    fn clock_counts_from_the_start_and_ignores_samples_before_it() {
        let mut clock = UsefulClock::new(RATE);
        assert_eq!(clock.position_at(ms(500)), 0);
        assert!(!clock.is_started());
        clock.start(ms(1_000));
        assert_eq!(
            clock.position_at(ms(999)),
            0,
            "before origin clamps to base"
        );
        assert_eq!(clock.position_at(ms(2_000)), 48_000);
        assert!((clock.useful_secs(ms(3_500)) - 2.5).abs() < 1e-9);
    }

    #[test]
    fn pause_freezes_the_timer_and_resume_continues_from_the_cut() {
        let mut clock = UsefulClock::new(RATE);
        clock.start(ms(0));
        let cut = clock.pause(ms(10_000)).expect("running clock pauses");
        assert_eq!(cut, 480_000);
        // Thirty seconds of pause: the timer does not move.
        assert!((clock.useful_secs(ms(40_000)) - 10.0).abs() < 1e-9);
        assert!(clock.resume(ms(40_000)));
        // Two seconds after resuming: 12 s of useful time, not 42 s.
        assert!((clock.useful_secs(ms(42_000)) - 12.0).abs() < 1e-9);
        assert_eq!(clock.position_at(ms(42_000)), 576_000);
    }

    #[test]
    fn pause_and_resume_are_idempotent_and_bump_the_generation() {
        let mut clock = UsefulClock::new(RATE);
        assert_eq!(clock.pause(ms(5)), None, "cannot pause before start");
        clock.start(ms(0));
        let g = clock.generation();
        clock.pause(ms(1_000));
        assert_eq!(clock.pause(ms(2_000)), None, "already paused");
        assert!(clock.generation() > g);
        assert!(clock.resume(ms(3_000)));
        assert!(!clock.resume(ms(4_000)), "already running");
        clock.start(ms(9_000));
        assert_eq!(
            clock.position_at(ms(4_000)),
            96_000,
            "start is a no-op later"
        );
    }

    #[test]
    fn admission_drops_everything_at_or_after_the_cut() {
        assert_eq!(admitted_len(100, 50, None), 50);
        assert_eq!(admitted_len(100, 50, Some(120)), 20);
        assert_eq!(admitted_len(120, 50, Some(120)), 0);
        assert_eq!(admitted_len(500, 50, Some(120)), 0);
        let mut clock = UsefulClock::new(RATE);
        assert_eq!(clock.admission_limit(), Some(0), "nothing before start");
        clock.start(ms(0));
        assert_eq!(clock.admission_limit(), None);
        clock.pause(ms(1_000));
        assert_eq!(clock.admission_limit(), Some(48_000));
    }

    #[test]
    fn paused_speech_never_gets_a_position_inside_the_files() {
        // A phrase spoken during a 30 s pause would be captured between 10 s and 40 s.
        let mut clock = UsefulClock::new(RATE);
        clock.start(ms(0));
        let cut = clock.pause(ms(10_000)).expect("pause");
        let phrase_pos = clock.position_at(ms(20_000));
        assert_eq!(admitted_len(phrase_pos, 960, clock.admission_limit()), 0);
        clock.resume(ms(40_000));
        // After resuming, new audio starts exactly at the cut: no overlap, no hole.
        assert_eq!(clock.position_at(ms(40_000)), cut);
    }
}
