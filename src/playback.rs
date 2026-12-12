use std::time::{Duration, Instant};

/// Wall-clock tracker for playback position that correctly excludes paused time.
///
/// Time is passed in explicitly so the logic is deterministic and testable.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlaybackClock {
    started_at: Option<Instant>,
    paused_total: Duration,
    paused_since: Option<Instant>,
}

impl PlaybackClock {
    /// Start (or restart) the clock at `now`, discarding any previous session.
    pub fn start(&mut self, now: Instant) {
        *self = Self {
            started_at: Some(now),
            ..Self::default()
        };
    }

    /// Freeze the clock at `now`. Has no effect if already paused or idle.
    pub fn pause(&mut self, now: Instant) {
        if self.started_at.is_some() && self.paused_since.is_none() {
            self.paused_since = Some(now);
        }
    }

    /// Unfreeze the clock at `now`, excluding the paused interval.
    pub fn resume(&mut self, now: Instant) {
        if let Some(since) = self.paused_since.take() {
            self.paused_total += now.saturating_duration_since(since);
        }
    }

    /// Return the clock to its idle state (elapsed = 0).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Playback position at `now`: time since start minus all paused time.
    pub fn elapsed_at(&self, now: Instant) -> Duration {
        let Some(started_at) = self.started_at else {
            return Duration::ZERO;
        };
        let reference = self.paused_since.unwrap_or(now);
        reference
            .saturating_duration_since(started_at)
            .saturating_sub(self.paused_total)
    }
}

/// Clamp an elapsed position to `[0, total]`. A non-positive `total` means
/// the duration is unknown, so only the lower bound is applied.
pub fn clamp_elapsed(elapsed: f64, total: f64) -> f64 {
    let elapsed = elapsed.max(0.0);
    if total > 0.0 {
        elapsed.min(total)
    } else {
        elapsed
    }
}

#[cfg(feature = "audio-playback")]
mod rodio_backend {
    use anyhow::{Context, Result};
    use rodio::{Decoder, OutputStream, Sink};
    use std::fs::File;
    use std::io::BufReader;
    use std::process::{Child, Command};
    use std::time::Instant;

    use super::PlaybackClock;

    fn find_pulse_player() -> Option<String> {
        ["paplay", "pacat"].iter().find_map(|bin| {
            let output = Command::new(bin).arg("--version").output().ok()?;
            if output.status.success() {
                Some((*bin).to_string())
            } else {
                None
            }
        })
    }

    enum PlaybackBackend {
        Rodio { _stream: OutputStream, sink: Sink },
        PulseCli { program: String },
    }

    pub struct AudioPlayer {
        backend: PlaybackBackend,
        paplay_child: Option<Child>,
        pub current_file: Option<String>,
        clock: PlaybackClock,
        duration_secs: f64,
    }

    impl AudioPlayer {
        pub fn new() -> Option<Self> {
            let (stream, stream_handle) = match OutputStream::try_default() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("[playback] Failed to open default output stream: {e}");
                    if let Some(program) = find_pulse_player() {
                        eprintln!("[playback] Falling back to {program} backend");
                        return Some(Self {
                            backend: PlaybackBackend::PulseCli { program },
                            paplay_child: None,
                            current_file: None,
                            clock: PlaybackClock::default(),
                            duration_secs: 0.0,
                        });
                    }
                    return None;
                }
            };

            let sink = match Sink::try_new(&stream_handle) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("[playback] Failed to create sink: {e}");
                    if let Some(program) = find_pulse_player() {
                        eprintln!("[playback] Falling back to {program} backend");
                        return Some(Self {
                            backend: PlaybackBackend::PulseCli { program },
                            paplay_child: None,
                            current_file: None,
                            clock: PlaybackClock::default(),
                            duration_secs: 0.0,
                        });
                    }
                    return None;
                }
            };

            Some(Self {
                backend: PlaybackBackend::Rodio {
                    _stream: stream,
                    sink,
                },
                paplay_child: None,
                current_file: None,
                clock: PlaybackClock::default(),
                duration_secs: 0.0,
            })
        }

        pub fn play(&mut self, path: &str) -> Result<()> {
            self.stop();

            match &mut self.backend {
                PlaybackBackend::Rodio { sink, .. } => {
                    let file = File::open(path).context("Failed to open audio file")?;
                    let reader = BufReader::new(file);
                    let source = Decoder::new(reader).context("Failed to decode audio file")?;
                    sink.append(source);
                }
                PlaybackBackend::PulseCli { program } => {
                    let program_name = program.clone();
                    let child = Command::new(program_name.as_str())
                        .arg(path)
                        .spawn()
                        .with_context(|| format!("Failed to spawn {program_name}"))?;
                    self.paplay_child = Some(child);
                }
            }

            self.current_file = Some(path.to_string());
            self.clock.start(Instant::now());
            self.duration_secs = 0.0;

            eprintln!("[playback] Playing file: {path}");

            Ok(())
        }

        pub fn pause(&mut self) {
            if let PlaybackBackend::Rodio { sink, .. } = &mut self.backend {
                if !sink.is_paused() {
                    sink.pause();
                    self.clock.pause(Instant::now());
                }
            }
        }

        pub fn resume(&mut self) {
            if let PlaybackBackend::Rodio { sink, .. } = &mut self.backend {
                if sink.is_paused() {
                    sink.play();
                    self.clock.resume(Instant::now());
                }
            }
        }

        pub fn stop(&mut self) {
            match &mut self.backend {
                PlaybackBackend::Rodio { sink, .. } => sink.stop(),
                PlaybackBackend::PulseCli { .. } => {
                    if let Some(child) = &mut self.paplay_child {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                    self.paplay_child = None;
                }
            }
            self.clock.reset();
        }

        /// Reap a finished external player process so the UI sees playback end.
        /// Call once per frame; a no-op for the in-process rodio backend.
        pub fn refresh(&mut self) {
            if let Some(child) = &mut self.paplay_child {
                if !matches!(child.try_wait(), Ok(None)) {
                    self.paplay_child = None;
                    self.clock.reset();
                }
            }
        }

        pub fn is_playing(&self) -> bool {
            match &self.backend {
                PlaybackBackend::Rodio { sink, .. } => !sink.is_paused() && !sink.empty(),
                PlaybackBackend::PulseCli { .. } => self.paplay_child.is_some(),
            }
        }

        pub fn is_paused(&self) -> bool {
            match &self.backend {
                PlaybackBackend::Rodio { sink, .. } => sink.is_paused(),
                PlaybackBackend::PulseCli { .. } => false,
            }
        }

        pub fn set_volume(&self, volume: f32) {
            if let PlaybackBackend::Rodio { sink, .. } = &self.backend {
                sink.set_volume(volume.clamp(0.0, 1.0));
            }
        }

        pub fn get_volume(&self) -> f32 {
            match &self.backend {
                PlaybackBackend::Rodio { sink, .. } => sink.volume(),
                PlaybackBackend::PulseCli { .. } => 0.8,
            }
        }

        pub fn is_stopped(&self) -> bool {
            match &self.backend {
                PlaybackBackend::Rodio { sink, .. } => sink.empty(),
                PlaybackBackend::PulseCli { .. } => self.paplay_child.is_none(),
            }
        }

        pub fn get_elapsed_secs(&self) -> f64 {
            if self.is_stopped() {
                return 0.0;
            }

            self.clock.elapsed_at(Instant::now()).as_secs_f64()
        }

        pub fn get_duration_secs(&self) -> f64 {
            self.duration_secs
        }
    }

    impl Default for AudioPlayer {
        fn default() -> Self {
            Self::new().expect("Failed to create audio player")
        }
    }
}

#[cfg(feature = "audio-playback")]
pub use rodio_backend::AudioPlayer;

#[cfg(not(feature = "audio-playback"))]
pub struct AudioPlayer;

#[cfg(not(feature = "audio-playback"))]
impl AudioPlayer {
    pub fn new() -> Option<Self> {
        None
    }

    pub fn play(&self, _path: &str) -> Result<(), String> {
        Err("Audio playback not available (compile with audio-playback feature)".to_string())
    }

    pub fn pause(&mut self) {}
    pub fn resume(&mut self) {}
    pub fn stop(&mut self) {}
    pub fn refresh(&mut self) {}
    pub fn is_playing(&self) -> bool {
        false
    }
    pub fn is_paused(&self) -> bool {
        false
    }
    pub fn set_volume(&self, _volume: f32) {}
    pub fn get_volume(&self) -> f32 {
        0.8
    }
    pub fn is_stopped(&self) -> bool {
        true
    }
    pub fn get_elapsed_secs(&self) -> f64 {
        0.0
    }
    pub fn get_duration_secs(&self) -> f64 {
        0.0
    }
}

#[cfg(test)]
mod clock_tests {
    use super::{Duration, Instant, PlaybackClock};

    fn secs(clock: &PlaybackClock, now: Instant) -> f64 {
        clock.elapsed_at(now).as_secs_f64()
    }

    #[test]
    fn idle_clock_reports_zero() {
        let clock = PlaybackClock::default();
        assert_eq!(secs(&clock, Instant::now()), 0.0);
    }

    #[test]
    fn running_clock_reports_wall_time_since_start() {
        let t0 = Instant::now();
        let mut clock = PlaybackClock::default();
        clock.start(t0);
        assert_eq!(secs(&clock, t0 + Duration::from_secs(5)), 5.0);
    }

    #[test]
    fn paused_clock_freezes() {
        let t0 = Instant::now();
        let mut clock = PlaybackClock::default();
        clock.start(t0);
        clock.pause(t0 + Duration::from_secs(4));
        assert_eq!(secs(&clock, t0 + Duration::from_secs(4)), 4.0);
        assert_eq!(secs(&clock, t0 + Duration::from_secs(60)), 4.0);
    }

    #[test]
    fn resumed_clock_excludes_paused_time() {
        let t0 = Instant::now();
        let mut clock = PlaybackClock::default();
        clock.start(t0);
        clock.pause(t0 + Duration::from_secs(4));
        clock.resume(t0 + Duration::from_secs(10));
        assert_eq!(secs(&clock, t0 + Duration::from_secs(13)), 7.0);
    }

    #[test]
    fn multiple_pauses_accumulate() {
        let t0 = Instant::now();
        let mut clock = PlaybackClock::default();
        clock.start(t0);
        clock.pause(t0 + Duration::from_secs(2));
        clock.resume(t0 + Duration::from_secs(5));
        clock.pause(t0 + Duration::from_secs(6));
        clock.resume(t0 + Duration::from_secs(20));
        assert_eq!(secs(&clock, t0 + Duration::from_secs(21)), 4.0);
    }

    #[test]
    fn double_pause_and_resume_are_idempotent() {
        let t0 = Instant::now();
        let mut clock = PlaybackClock::default();
        clock.start(t0);
        clock.pause(t0 + Duration::from_secs(1));
        clock.pause(t0 + Duration::from_secs(3));
        clock.resume(t0 + Duration::from_secs(5));
        clock.resume(t0 + Duration::from_secs(6));
        assert_eq!(secs(&clock, t0 + Duration::from_secs(7)), 3.0);
    }

    #[test]
    fn start_resets_previous_session() {
        let t0 = Instant::now();
        let mut clock = PlaybackClock::default();
        clock.start(t0);
        clock.pause(t0 + Duration::from_secs(3));
        let t1 = t0 + Duration::from_secs(50);
        clock.start(t1);
        assert_eq!(secs(&clock, t1 + Duration::from_secs(2)), 2.0);
    }

    #[test]
    fn reset_returns_to_zero() {
        let t0 = Instant::now();
        let mut clock = PlaybackClock::default();
        clock.start(t0);
        clock.reset();
        assert_eq!(secs(&clock, t0 + Duration::from_secs(9)), 0.0);
    }

    #[test]
    fn clamp_to_duration_caps_elapsed_at_total() {
        assert_eq!(super::clamp_elapsed(330.0, 180.0), 180.0);
        assert_eq!(super::clamp_elapsed(42.0, 180.0), 42.0);
        assert_eq!(super::clamp_elapsed(-1.0, 180.0), 0.0);
        // Unknown total (0) must not hide progress.
        assert_eq!(super::clamp_elapsed(42.0, 0.0), 42.0);
    }
}
