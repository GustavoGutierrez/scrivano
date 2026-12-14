//! Dual-track audio capture: microphone and system output, recorded in parallel.
//!
//! ## Pipeline
//!
//! ```text
//!  PulseAudio ── stream (F32LE mono 48 kHz) ──► capture thread (one per track)
//!                                                │ copy into a pooled block, stamp position
//!                                                ├──► bounded channel ──► writer thread
//!                                                │                        (60 s WAV parts)
//!                                                └──► lossy channel ───► analysis thread
//!                                                     (levels, waveform, FFT) ──► UI
//! ```
//!
//! * Each track owns a PulseAudio context and stream on its own thread
//!   ([`pulse::spawn_track_capture`]). The thread only copies samples into a block taken from
//!   a preallocated pool, stamps it with the track, a sequence number and its position on
//!   the session timeline, and hands it over with `try_send`. No locks are held while
//!   copying, and there is no file IO, SQLite, FFT or inference in that path.
//! * Positions are absolute sample indices of the *useful* timeline (paused time excluded)
//!   shared by both tracks ([`clock::UsefulClock`]), so the writer can align the tracks by
//!   zero-filling whatever lies before a block ([`align`]).
//! * The writer ([`parts::PartWriter`]) stores PCM16 WAV parts of [`PART_SECONDS`] seconds:
//!   `.part` while open, then header finalized, fsync, rename to `.wav` and registration in
//!   SQLite.
//! * After "Finalizar" the parts are mixed into one listening file, `recording.wav` in the
//!   recording's own folder ([`crate::recording_folder`]; `grabacion_<ts>.wav` for older
//!   sessions) ([`assemble`]), and each track is transcribed on its own ([`resample`]
//!   48 → 16 kHz).
//! * Unfinished sessions found at start-up are classified and repaired from copies
//!   ([`recovery`]).

pub mod align;
pub mod analysis;
pub mod assemble;
pub mod audio_export;
pub mod backoff;
pub mod clock;
pub mod engine;
pub mod level;
pub mod loudness;
pub mod manifest;
pub mod mix;
pub mod parts;
pub mod pulse;
pub mod recovery;
pub mod resample;
pub mod spectrum;
pub mod wavfile;

use serde::{Deserialize, Serialize};

/// Sample rate of every captured track (Hz).
pub const SAMPLE_RATE: u32 = 48_000;
/// Length of one WAV part on disk.
pub const PART_SECONDS: u32 = 60;
/// Samples in one full part.
pub const PART_SAMPLES: u64 = SAMPLE_RATE as u64 * PART_SECONDS as u64;
/// Samples preallocated for each pooled block (20 ms).
pub const BLOCK_SAMPLES: usize = (SAMPLE_RATE / 50) as usize;

/// Converts a sample count at [`SAMPLE_RATE`] to seconds.
pub fn samples_to_secs(samples: u64) -> f64 {
    samples as f64 / f64::from(SAMPLE_RATE)
}

/// Converts seconds to a sample count at [`SAMPLE_RATE`] (negative values become 0).
pub fn secs_to_samples(secs: f64) -> u64 {
    if secs.is_finite() && secs > 0.0 {
        (secs * f64::from(SAMPLE_RATE)).round() as u64
    } else {
        0
    }
}

/// One of the two recorded tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    /// The chosen input (the user's voice).
    Mic,
    /// The monitor of the chosen output (the other people in a call).
    System,
}

impl TrackKind {
    pub const ALL: [TrackKind; 2] = [TrackKind::Mic, TrackKind::System];

    /// Stable key used in file names and the database.
    pub fn key(self) -> &'static str {
        match self {
            TrackKind::Mic => "mic",
            TrackKind::System => "system",
        }
    }

    /// Parses [`TrackKind::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "mic" => Some(TrackKind::Mic),
            "system" => Some(TrackKind::System),
            _ => None,
        }
    }

    /// Voice label stored with transcript segments (spec §7 "Voces"). This is data (a
    /// voice key saved in the library), always in Spanish: show
    /// [`display_label`](Self::display_label) instead.
    pub fn speaker_label(self) -> &'static str {
        match self {
            TrackKind::Mic => "Micrófono",  // i18n-ignore
            TrackKind::System => "Sistema", // i18n-ignore
        }
    }

    /// Name of the track in the interface language ("Micrófono" / "Microphone").
    pub fn display_label(self) -> &'static str {
        match self {
            TrackKind::Mic => crate::tr!(es: "Micrófono", en: "Microphone"),
            TrackKind::System => crate::tr!(es: "Sistema", en: "System audio"),
        }
    }
}

/// What a recording captures (Ajustes → Audio → "Modo de captura").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    /// Microphone and system output in two tracks (default).
    #[default]
    MicAndSystem,
    MicOnly,
    SystemOnly,
}

impl CaptureMode {
    /// Tracks this mode records, microphone first.
    pub fn tracks(self) -> &'static [TrackKind] {
        match self {
            CaptureMode::MicAndSystem => &TrackKind::ALL,
            CaptureMode::MicOnly => &[TrackKind::Mic],
            CaptureMode::SystemOnly => &[TrackKind::System],
        }
    }

    pub fn includes(self, track: TrackKind) -> bool {
        self.tracks().contains(&track)
    }

    /// Mode that records exactly `tracks` (`None` when empty).
    pub fn from_tracks(tracks: &[TrackKind]) -> Option<Self> {
        let mic = tracks.contains(&TrackKind::Mic);
        let system = tracks.contains(&TrackKind::System);
        match (mic, system) {
            (true, true) => Some(CaptureMode::MicAndSystem),
            (true, false) => Some(CaptureMode::MicOnly),
            (false, true) => Some(CaptureMode::SystemOnly),
            (false, false) => None,
        }
    }

    /// Plain-Spanish label used by the segmented control.
    pub fn label(self) -> &'static str {
        match self {
            CaptureMode::MicAndSystem => crate::tr!(es: "Micrófono + sistema", en: "Mic + system"),
            CaptureMode::MicOnly => crate::tr!(es: "Solo micrófono", en: "Mic only"),
            CaptureMode::SystemOnly => crate::tr!(es: "Solo sistema", en: "System only"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            CaptureMode::MicAndSystem => "mic_and_system",
            CaptureMode::MicOnly => "mic_only",
            CaptureMode::SystemOnly => "system_only",
        }
    }
}

/// Samples captured by one track, positioned on the session's useful timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioBlock {
    pub track: TrackKind,
    /// Sequence number per track (gaps reveal blocks dropped on a full queue).
    pub seq: u64,
    /// Useful-timeline index of `samples[0]`.
    pub position: u64,
    pub samples: Vec<f32>,
}

/// Level summary of one delivered fragment for the live analysis (lossy channel).
#[derive(Debug, Clone, PartialEq)]
pub struct VizFrame {
    pub track: TrackKind,
    /// Largest absolute sample (0..=1).
    pub peak: f32,
    /// Root mean square (0..=1).
    pub rms: f32,
    /// Samples the fragment had (weights its RMS in the meter's window).
    pub len: usize,
    /// Seconds since the engine started (monotonic).
    pub at: f64,
    /// Copy of the 48 kHz samples (a pooled buffer) while a view draws the waveform or
    /// the spectrum; `None` otherwise or when the pool ran dry.
    pub samples: Option<Vec<f32>>,
}

/// Something worth keeping on the recording timeline (`recording_events`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureEvent {
    /// Useful-timeline position in samples at [`SAMPLE_RATE`].
    pub position: u64,
    /// Local wall-clock time (`%Y-%m-%d %H:%M:%S`).
    pub wall_time: String,
    pub kind: EventKind,
    pub track: Option<TrackKind>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Marker,
    Pause,
    Resume,
    /// Samples that never arrived (device lost, full queue, server hole).
    Gap,
    /// The timeline was re-anchored (clock jump, sustained drift).
    Discontinuity,
    DeviceChange,
}

impl EventKind {
    pub fn key(self) -> &'static str {
        match self {
            EventKind::Marker => "marker",
            EventKind::Pause => "pause",
            EventKind::Resume => "resume",
            EventKind::Gap => "gap",
            EventKind::Discontinuity => "discontinuity",
            EventKind::DeviceChange => "device_change",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_conversions_round_trip() {
        assert_eq!(secs_to_samples(1.0), 48_000);
        assert_eq!(secs_to_samples(0.037), 1_776);
        assert_eq!(secs_to_samples(-3.0), 0);
        assert_eq!(secs_to_samples(f64::NAN), 0);
        assert!((samples_to_secs(72_000) - 1.5).abs() < 1e-12);
        assert_eq!(PART_SAMPLES, 2_880_000);
        assert_eq!(BLOCK_SAMPLES, 960);
    }

    #[test]
    fn capture_modes_list_their_tracks() {
        assert_eq!(CaptureMode::default(), CaptureMode::MicAndSystem);
        assert_eq!(CaptureMode::MicOnly.tracks(), &[TrackKind::Mic]);
        assert!(CaptureMode::MicAndSystem.includes(TrackKind::System));
        assert!(!CaptureMode::MicOnly.includes(TrackKind::System));
        assert_eq!(
            CaptureMode::from_tracks(&[TrackKind::System]),
            Some(CaptureMode::SystemOnly)
        );
        assert_eq!(CaptureMode::from_tracks(&[]), None);
    }

    #[test]
    fn track_keys_round_trip_and_labels_are_spanish() {
        for track in TrackKind::ALL {
            assert_eq!(TrackKind::from_key(track.key()), Some(track));
        }
        assert_eq!(TrackKind::Mic.speaker_label(), "Micrófono");
        assert_eq!(TrackKind::System.speaker_label(), "Sistema");
        assert_eq!(TrackKind::from_key("other"), None);
    }

    #[test]
    fn display_labels_follow_the_language_but_stored_keys_do_not() {
        use crate::i18n::{with_lang, Lang};
        with_lang(Lang::En, || {
            assert_eq!(TrackKind::Mic.display_label(), "Microphone");
            assert_eq!(TrackKind::System.display_label(), "System audio");
            assert_eq!(TrackKind::Mic.speaker_label(), "Micrófono");
            assert_eq!(CaptureMode::MicOnly.label(), "Mic only");
        });
        assert_eq!(TrackKind::Mic.display_label(), "Micrófono");
    }

    #[test]
    fn capture_mode_serializes_in_snake_case() {
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            mode: CaptureMode,
        }
        let text = toml::to_string(&Wrapper {
            mode: CaptureMode::SystemOnly,
        })
        .expect("serialize");
        assert!(text.contains("system_only"));
    }
}
