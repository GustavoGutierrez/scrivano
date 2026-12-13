//! On-disk layout of a capture session.
//!
//! New recordings capture straight into their own folder
//! (`<recordings>/<YYYY-MM-DD_HHMM_id6>/`, see [`crate::recording_folder`]), which also
//! holds the mix and the transcript. Recordings made before used:
//!
//! ```text
//! <recordings>/sessions/<session_id>/
//!     session.json            format, tracks and labels (written at start)
//!     mic_0000.wav            closed parts (60 s, PCM16 mono 48 kHz)
//!     mic_0001.part           part being written
//!     system_0000.wav
//!     finished                marker: audio saved and registered
//! ```
//!
//! `session.json` is what makes recovery safe: it states the format, so a `.part` is only
//! repaired when its header agrees with it.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::wavfile::ExpectedFormat;
use super::{CaptureMode, TrackKind, PART_SECONDS, SAMPLE_RATE};

pub const MANIFEST_FILE: &str = "session.json";
pub const FINISHED_MARKER: &str = "finished";
pub const SESSIONS_DIR: &str = "sessions";
pub const MANIFEST_VERSION: u32 = 1;

/// One recorded track as declared at start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestTrack {
    pub kind: TrackKind,
    /// PulseAudio source name (input, or the monitor of the chosen output).
    pub source: String,
    /// Descriptive device name shown to the user.
    pub device_label: String,
}

/// Contents of `session.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionManifest {
    pub version: u32,
    pub session_id: String,
    /// Local wall-clock time of the start (`%Y-%m-%d %H:%M:%S`).
    pub started_at: String,
    pub mode: CaptureMode,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub part_seconds: u32,
    pub tracks: Vec<ManifestTrack>,
    #[serde(default)]
    pub title: Option<String>,
    /// Origin declared by the user (Google Meet, Zoom…), never inferred.
    #[serde(default)]
    pub source_app: Option<String>,
}

impl SessionManifest {
    pub fn new(
        session_id: &str,
        started_at: &str,
        mode: CaptureMode,
        tracks: Vec<ManifestTrack>,
    ) -> Self {
        Self {
            version: MANIFEST_VERSION,
            session_id: session_id.to_string(),
            started_at: started_at.to_string(),
            mode,
            sample_rate: SAMPLE_RATE,
            channels: 1,
            bits_per_sample: 16,
            part_seconds: PART_SECONDS,
            tracks,
            title: None,
            source_app: None,
        }
    }

    pub fn format(&self) -> ExpectedFormat {
        ExpectedFormat {
            sample_rate: self.sample_rate,
            channels: self.channels,
            bits_per_sample: self.bits_per_sample,
        }
    }

    pub fn part_samples(&self) -> u64 {
        u64::from(self.sample_rate) * u64::from(self.part_seconds)
    }

    /// Writes `session.json` atomically (temporary file, fsync, rename).
    pub fn write(&self, dir: &Path) -> io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = dir.join(format!("{MANIFEST_FILE}.tmp"));
        {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&tmp, dir.join(MANIFEST_FILE))
    }

    pub fn read(dir: &Path) -> io::Result<Self> {
        let text = std::fs::read_to_string(dir.join(MANIFEST_FILE))?;
        serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

/// Session identifier from a local timestamp and the process id (unique per start).
pub fn session_id(local_compact_time: &str, pid: u32) -> String {
    format!("{local_compact_time}-{pid}")
}

/// Root folder holding the sessions of older recordings (new ones use their own folder).
pub fn sessions_root(recordings_folder: &Path) -> PathBuf {
    recordings_folder.join(SESSIONS_DIR)
}

/// File name of part `index` of `track`: `.part` while open, `.wav` once closed.
pub fn part_file_name(track: TrackKind, index: u32, open: bool) -> String {
    let ext = if open { "part" } else { "wav" };
    format!("{}_{:04}.{}", track.key(), index, ext)
}

/// Name of the repaired copy of an open part.
pub fn recovered_file_name(track: TrackKind, index: u32) -> String {
    format!("{}_{:04}.recovered.wav", track.key(), index)
}

/// What a file name in a session folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartName {
    Closed { track: TrackKind, index: u32 },
    Open { track: TrackKind, index: u32 },
    Recovered { track: TrackKind, index: u32 },
}

/// Parses the names produced by [`part_file_name`] and [`recovered_file_name`].
pub fn parse_part_name(name: &str) -> Option<PartName> {
    let (stem, kind) = if let Some(stem) = name.strip_suffix(".recovered.wav") {
        (stem, 2)
    } else if let Some(stem) = name.strip_suffix(".part") {
        (stem, 1)
    } else if let Some(stem) = name.strip_suffix(".wav") {
        (stem, 0)
    } else {
        return None;
    };
    let (track, index) = stem.rsplit_once('_')?;
    let track = TrackKind::from_key(track)?;
    if index.len() != 4 || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let index: u32 = index.parse().ok()?;
    Some(match kind {
        0 => PartName::Closed { track, index },
        1 => PartName::Open { track, index },
        _ => PartName::Recovered { track, index },
    })
}

/// Marks the session as saved (its audio is registered as a recording).
pub fn mark_finished(dir: &Path, recording_id: Option<i64>) -> io::Result<()> {
    let body = recording_id.map(|id| id.to_string()).unwrap_or_default();
    std::fs::write(dir.join(FINISHED_MARKER), body)
}

pub fn is_finished(dir: &Path) -> bool {
    dir.join(FINISHED_MARKER).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> SessionManifest {
        SessionManifest::new(
            "20261212-101500-42",
            "2026-12-12 10:15:00",
            CaptureMode::MicAndSystem,
            vec![ManifestTrack {
                kind: TrackKind::Mic,
                source: "alsa_input.usb".into(),
                device_label: "MV-SILICON GS3 · USB".into(),
            }],
        )
    }

    #[test]
    fn part_names_round_trip() {
        assert_eq!(part_file_name(TrackKind::Mic, 3, true), "mic_0003.part");
        assert_eq!(
            part_file_name(TrackKind::System, 12, false),
            "system_0012.wav"
        );
        assert_eq!(
            parse_part_name("system_0012.wav"),
            Some(PartName::Closed {
                track: TrackKind::System,
                index: 12
            })
        );
        assert_eq!(
            parse_part_name("mic_0003.part"),
            Some(PartName::Open {
                track: TrackKind::Mic,
                index: 3
            })
        );
        assert_eq!(
            parse_part_name(&recovered_file_name(TrackKind::Mic, 7)),
            Some(PartName::Recovered {
                track: TrackKind::Mic,
                index: 7
            })
        );
        for bad in [
            "session.json",
            "mic_3.wav",
            "voice_0001.wav",
            "mic_00a1.wav",
        ] {
            assert_eq!(parse_part_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn manifest_round_trips_and_marks_finish() {
        let dir = tempfile::tempdir().expect("tempdir");
        let m = manifest();
        m.write(dir.path()).expect("write");
        assert_eq!(SessionManifest::read(dir.path()).expect("read"), m);
        assert_eq!(m.part_samples(), 2_880_000);
        assert!(!is_finished(dir.path()));
        mark_finished(dir.path(), Some(9)).expect("mark");
        assert!(is_finished(dir.path()));
    }

    #[test]
    fn session_ids_and_roots_are_predictable() {
        assert_eq!(session_id("20261212-101500", 42), "20261212-101500-42");
        assert_eq!(sessions_root(Path::new("/r")), PathBuf::from("/r/sessions"));
    }
}
