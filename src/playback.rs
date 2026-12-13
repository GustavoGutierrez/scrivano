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

/// Playback speeds offered by the player.
pub const PLAYBACK_SPEEDS: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];

/// Seconds skipped by the ±10 s buttons and the arrow keys.
pub const SKIP_SECS: f64 = 10.0;

/// Label of a speed: `0,75×`, `1×`, `1,5×` in Spanish (`0.75×`, `1.5×` in English).
pub fn speed_label(speed: f32) -> String {
    let text = format!("{:.2}", speed);
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    match crate::i18n::lang() {
        crate::i18n::Lang::Es => format!("{}×", trimmed.replace('.', ",")),
        crate::i18n::Lang::En => format!("{trimmed}×"),
    }
}

/// Target of a relative jump, clamped to `[0, total]` (no upper bound if `total` ≤ 0).
pub fn skip_target(position: f64, delta: f64, total: f64) -> f64 {
    let target = (position + delta).max(0.0);
    if total > 0.0 {
        target.min(total)
    } else {
        target
    }
}

/// Media position from rodio's reported position.
///
/// rodio 0.19 tracks the position *after* its speed stage and rescales every counted
/// sample by the current speed, so `Sink::get_pos` is neither media time nor stable
/// across speed changes. With `seek_raw` (the value last passed to `try_seek`) and
/// `seek_speed` (the speed at that moment) the media time is exact for any later speed.
pub fn media_position(seek_raw: f64, seek_speed: f32, raw: f64, speed: f32) -> f64 {
    let seek_speed = valid_speed(seek_speed);
    let speed = valid_speed(speed);
    seek_raw * seek_speed + (raw - seek_raw) * speed
}

/// Value to pass to rodio's `try_seek` to land on `media_secs` at `speed` (its speed
/// stage multiplies the requested position by the speed factor).
pub fn raw_seek_target(media_secs: f64, speed: f32) -> f64 {
    media_secs.max(0.0) / valid_speed(speed)
}

/// What the player plays of a dual-track recording ("Mezcla / Micrófono / Sistema").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayerTrack {
    /// The listening mix (`recording.wav`, or `grabacion_<ts>.wav` for older recordings,
    /// where it is the only file).
    #[default]
    Mix,
    /// One capture track alone.
    Track(crate::capture::TrackKind),
}

impl PlayerTrack {
    pub fn label(self) -> &'static str {
        match self {
            PlayerTrack::Mix => tr!(es: "Mezcla", en: "Mix"),
            PlayerTrack::Track(track) => track.display_label(),
        }
    }

    /// Choices for a recording with these capture tracks: none unless there are two (a
    /// single track is already what the mix contains).
    pub fn choices(tracks: &[crate::capture::TrackKind]) -> Vec<PlayerTrack> {
        if tracks.len() < 2 {
            return Vec::new();
        }
        std::iter::once(PlayerTrack::Mix)
            .chain(
                crate::capture::TrackKind::ALL
                    .into_iter()
                    .filter(|t| tracks.contains(t))
                    .map(PlayerTrack::Track),
            )
            .collect()
    }
}

/// Speed used in position maths: invalid values (≤ 0, NaN) count as 1×.
fn valid_speed(speed: f32) -> f64 {
    if speed.is_finite() && speed > 0.0 {
        f64::from(speed)
    } else {
        1.0
    }
}

#[cfg(feature = "audio-playback")]
mod rodio_backend {
    use anyhow::{Context, Result};
    use rodio::{Decoder, OutputStream, Sink};
    use std::fs::File;
    use std::io::BufReader;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    use super::{media_position, raw_seek_target, PlaybackClock};

    /// After a seek rodio reports the new position within ~5 ms (its control period);
    /// until then the target is shown so the playhead never jumps back.
    const SEEK_HOLD: Duration = Duration::from_millis(80);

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
        speed: f32,
        /// Raw value last passed to `Sink::try_seek` and the speed at that moment.
        seek_raw: f64,
        seek_speed: f32,
        seek_hold: Option<(f64, Instant)>,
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
                            speed: 1.0,
                            seek_raw: 0.0,
                            seek_speed: 1.0,
                            seek_hold: None,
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
                            speed: 1.0,
                            seek_raw: 0.0,
                            seek_speed: 1.0,
                            seek_hold: None,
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
                speed: 1.0,
                seek_raw: 0.0,
                seek_speed: 1.0,
                seek_hold: None,
            })
        }

        pub fn play(&mut self, path: &str) -> Result<()> {
            self.stop();

            match &mut self.backend {
                PlaybackBackend::Rodio { sink, .. } => {
                    let file = File::open(path).context("Failed to open audio file")?;
                    let reader = BufReader::new(file);
                    let source = Decoder::new(reader).context("Failed to decode audio file")?;
                    sink.set_speed(self.speed);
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
            self.seek_raw = 0.0;
            self.seek_speed = self.speed;
            self.seek_hold = None;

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

        /// Current position in the recording (seconds of audio, whatever the speed).
        /// rodio's own position is the source of truth; the wall clock is only used by
        /// the external `paplay` backend.
        pub fn get_elapsed_secs(&self) -> f64 {
            if self.is_stopped() {
                return 0.0;
            }
            match &self.backend {
                PlaybackBackend::Rodio { sink, .. } => {
                    if let Some((target, at)) = self.seek_hold {
                        if at.elapsed() < SEEK_HOLD {
                            return target;
                        }
                    }
                    let raw = sink.get_pos().as_secs_f64();
                    media_position(self.seek_raw, self.seek_speed, raw, self.speed).max(0.0)
                }
                PlaybackBackend::PulseCli { .. } => {
                    self.clock.elapsed_at(Instant::now()).as_secs_f64()
                }
            }
        }

        /// Seeking, speed and volume need the in-process rodio backend; `paplay` can
        /// only play from the start.
        pub fn supports_controls(&self) -> bool {
            matches!(self.backend, PlaybackBackend::Rodio { .. })
        }

        /// Jumps to `secs`. If playback already ended, the file is reopened first.
        pub fn seek(&mut self, secs: f64) -> Result<()> {
            if !self.supports_controls() {
                anyhow::bail!("Seeking is not supported by the external player");
            }
            if self.is_stopped() {
                let path = self
                    .current_file
                    .clone()
                    .context("Nothing loaded to seek in")?;
                self.play(&path)?;
            }
            let raw = raw_seek_target(secs, self.speed);
            if let PlaybackBackend::Rodio { sink, .. } = &self.backend {
                sink.try_seek(Duration::from_secs_f64(raw))
                    .map_err(|e| anyhow::anyhow!("Seek failed: {e}"))?;
            }
            self.seek_raw = raw;
            self.seek_speed = self.speed;
            self.seek_hold = Some((secs.max(0.0), Instant::now()));
            Ok(())
        }

        /// Playback speed (1.0 = normal). Kept for the next file too.
        pub fn set_speed(&mut self, speed: f32) {
            if !(speed.is_finite() && speed > 0.0) {
                return;
            }
            self.speed = speed;
            if let PlaybackBackend::Rodio { sink, .. } = &self.backend {
                sink.set_speed(speed);
            }
        }

        pub fn speed(&self) -> f32 {
            self.speed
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
    pub fn supports_controls(&self) -> bool {
        false
    }
    pub fn seek(&mut self, _secs: f64) -> Result<(), String> {
        Err("Audio playback not available (compile with audio-playback feature)".to_string())
    }
    pub fn set_speed(&mut self, _speed: f32) {}
    pub fn speed(&self) -> f32 {
        1.0
    }
}

#[cfg(test)]
mod player_track_tests {
    use super::PlayerTrack;
    use crate::capture::TrackKind;

    #[test]
    fn dual_track_recordings_offer_mix_mic_and_system() {
        assert_eq!(
            PlayerTrack::choices(&[TrackKind::System, TrackKind::Mic]),
            vec![
                PlayerTrack::Mix,
                PlayerTrack::Track(TrackKind::Mic),
                PlayerTrack::Track(TrackKind::System)
            ]
        );
        assert!(PlayerTrack::choices(&[TrackKind::Mic]).is_empty());
        assert!(PlayerTrack::choices(&[]).is_empty());
        assert_eq!(PlayerTrack::default(), PlayerTrack::Mix);
        assert_eq!(PlayerTrack::Mix.label(), "Mezcla");
        assert_eq!(PlayerTrack::Track(TrackKind::Mic).label(), "Micrófono");
        assert_eq!(PlayerTrack::Track(TrackKind::System).label(), "Sistema");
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
    fn speed_labels_use_a_decimal_comma() {
        let labels: Vec<String> = super::PLAYBACK_SPEEDS
            .iter()
            .map(|s| super::speed_label(*s))
            .collect();
        assert_eq!(labels, vec!["0,75×", "1×", "1,25×", "1,5×", "2×"]);
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(super::speed_label(1.5), "1.5×");
            assert_eq!(super::PlayerTrack::Mix.label(), "Mix");
        });
    }

    #[test]
    fn skip_target_clamps_to_the_recording() {
        assert_eq!(super::skip_target(5.0, -10.0, 60.0), 0.0);
        assert_eq!(super::skip_target(30.0, 10.0, 60.0), 40.0);
        assert_eq!(super::skip_target(55.0, 10.0, 60.0), 60.0);
        assert_eq!(super::skip_target(55.0, 10.0, 0.0), 65.0);
    }

    #[test]
    fn media_position_matches_rodio_at_normal_speed() {
        assert_eq!(super::media_position(0.0, 1.0, 12.5, 1.0), 12.5);
        assert_eq!(super::media_position(30.0, 1.0, 32.0, 1.0), 32.0);
    }

    #[test]
    fn media_position_survives_speed_changes() {
        // 20 s of media played at 1x, then speed set to 2x: rodio rescales the counted
        // samples and reports 10 s; the media position must still be 20 s.
        assert_eq!(super::media_position(0.0, 1.0, 10.0, 2.0), 20.0);
        // Seek to media 60 s while at 2x: rodio receives 30 s and then counts from there.
        let raw = super::raw_seek_target(60.0, 2.0);
        assert_eq!(raw, 30.0);
        assert_eq!(super::media_position(raw, 2.0, raw, 2.0), 60.0);
        // 4 s of media later (2 s of wall time at 2x), rodio reports 30 + 4/2.
        assert_eq!(super::media_position(raw, 2.0, 32.0, 2.0), 64.0);
        // Then slowing to 0.75x rescales the 4 counted seconds: 30 + 4/0.75.
        let reported = 30.0 + 4.0 / 0.75;
        assert!((super::media_position(raw, 2.0, reported, 0.75) - 64.0).abs() < 1e-9);
    }

    #[test]
    fn raw_seek_target_handles_invalid_speeds() {
        assert_eq!(super::raw_seek_target(10.0, 0.0), 10.0);
        assert_eq!(super::raw_seek_target(-5.0, 1.0), 0.0);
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
