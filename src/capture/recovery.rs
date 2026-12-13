//! Recovery of sessions interrupted by a crash, a kill or a power cut (spec §4.6, §9).
//!
//! Rules: closed parts are kept as they are; an open `.part` is used directly when its
//! header is already consistent (it was flushed), repaired into a *copy* when only its
//! sizes are stale, and left alone when its format is unknown. Originals are never
//! modified or deleted. Missing ranges become gaps, filled with silence when mixing.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use super::manifest::{
    is_finished, parse_part_name, recovered_file_name, sessions_root, PartName, SessionManifest,
    MANIFEST_FILE,
};
use super::wavfile::{inspect, repair_copy, PartHealth};
use super::TrackKind;

/// How a usable part was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartOrigin {
    /// Closed normally.
    Closed,
    /// Open part with a consistent header (flushed before the interruption).
    OpenConsistent,
    /// Repaired copy of an open part (made now or by an earlier recovery).
    Repaired,
}

/// A part that can be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsablePart {
    pub index: u32,
    pub path: PathBuf,
    pub start_sample: u64,
    pub length: u64,
    pub origin: PartOrigin,
}

/// Classification of one track of an interrupted session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackScan {
    pub track: TrackKind,
    pub usable: Vec<UsablePart>,
    /// Open parts whose data can be copied into a valid file: (index, path, samples).
    pub repairable: Vec<(u32, PathBuf, u64)>,
    /// Files that cannot be read (kept untouched).
    pub unreadable: Vec<PathBuf>,
}

impl TrackScan {
    /// Timeline end covered by usable and repairable parts.
    pub fn end_sample(&self, part_samples: u64) -> u64 {
        let usable = self.usable.iter().map(|p| p.start_sample + p.length);
        let repairable = self
            .repairable
            .iter()
            .map(|(index, _, len)| u64::from(*index) * part_samples + len);
        usable.chain(repairable).max().unwrap_or(0)
    }
}

/// What was found in a session folder.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionScan {
    pub dir: PathBuf,
    pub manifest: SessionManifest,
    pub tracks: Vec<TrackScan>,
}

impl SessionScan {
    /// Longest track, in samples (approximate useful length of the recording).
    pub fn length_samples(&self) -> u64 {
        let part = self.manifest.part_samples();
        self.tracks
            .iter()
            .map(|t| t.end_sample(part))
            .max()
            .unwrap_or(0)
    }

    /// Whether anything at all can be recovered.
    pub fn has_audio(&self) -> bool {
        self.tracks
            .iter()
            .any(|t| !t.usable.is_empty() || !t.repairable.is_empty())
    }
}

/// Session folders under `root` that have a manifest but were never finished.
pub fn find_unfinished(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join(MANIFEST_FILE).exists() && !is_finished(p))
        .collect();
    dirs.sort();
    dirs
}

/// Unfinished sessions of a recordings folder in both layouts: per-recording folders
/// (`<recordings>/<YYYY-MM-DD_HHMM_id6>/`, see [`crate::recording_folder`]) and the older
/// `<recordings>/sessions/<session_id>/`. Other folders of the recordings folder are
/// ignored even if they hold a `session.json`.
pub fn find_unfinished_sessions(recordings_folder: &Path) -> Vec<PathBuf> {
    let mut dirs = find_unfinished(&sessions_root(recordings_folder));
    dirs.extend(
        find_unfinished(recordings_folder)
            .into_iter()
            .filter(|d| crate::recording_folder::is_recording_folder(d)),
    );
    dirs
}

/// Classifies every part of the session in `dir` (read-only).
pub fn scan_session(dir: &Path) -> io::Result<SessionScan> {
    let manifest = SessionManifest::read(dir)?;
    let format = manifest.format();
    let part_samples = manifest.part_samples();

    #[derive(Default)]
    struct Found {
        closed: Option<PathBuf>,
        open: Option<PathBuf>,
        recovered: Option<PathBuf>,
    }
    let mut found: BTreeMap<(TrackKind, u32), Found> = BTreeMap::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        let Some(parsed) = name.to_str().and_then(parse_part_name) else {
            continue;
        };
        let path = entry.path();
        match parsed {
            PartName::Closed { track, index } => {
                found.entry((track, index)).or_default().closed = Some(path)
            }
            PartName::Open { track, index } => {
                found.entry((track, index)).or_default().open = Some(path)
            }
            PartName::Recovered { track, index } => {
                found.entry((track, index)).or_default().recovered = Some(path)
            }
        }
    }

    let mut tracks: Vec<TrackScan> = manifest
        .tracks
        .iter()
        .map(|t| TrackScan {
            track: t.kind,
            usable: Vec::new(),
            repairable: Vec::new(),
            unreadable: Vec::new(),
        })
        .collect();

    for ((track, index), files) in found {
        let Some(scan) = tracks.iter_mut().find(|t| t.track == track) else {
            continue;
        };
        let start_sample = u64::from(index) * part_samples;
        let usable = |path: PathBuf, length: u64, origin| UsablePart {
            index,
            path,
            start_sample,
            length,
            origin,
        };
        let candidates = [
            (files.closed, PartOrigin::Closed),
            (files.recovered, PartOrigin::Repaired),
        ];
        let mut resolved = false;
        for (path, origin) in candidates {
            let Some(path) = path else { continue };
            match inspect(&path, format)? {
                PartHealth::Complete { samples } if !resolved => {
                    scan.usable.push(usable(path, samples, origin));
                    resolved = true;
                }
                PartHealth::Complete { .. } => {}
                PartHealth::Repairable { .. } | PartHealth::Unknown => {
                    scan.unreadable.push(path);
                }
            }
        }
        if let Some(path) = files.open {
            if resolved {
                continue;
            }
            match inspect(&path, format)? {
                PartHealth::Complete { samples } => {
                    scan.usable
                        .push(usable(path, samples, PartOrigin::OpenConsistent));
                }
                PartHealth::Repairable { samples } if samples > 0 => {
                    scan.repairable.push((index, path, samples));
                }
                PartHealth::Repairable { .. } => {}
                PartHealth::Unknown => scan.unreadable.push(path),
            }
        }
    }
    Ok(SessionScan {
        dir: dir.to_path_buf(),
        manifest,
        tracks,
    })
}

/// Repairs the repairable parts into copies and returns the usable parts per track,
/// sorted by position. Never touches the originals.
pub fn repair_session(scan: &SessionScan) -> io::Result<Vec<(TrackKind, Vec<UsablePart>)>> {
    let format = scan.manifest.format();
    let part_samples = scan.manifest.part_samples();
    let mut out = Vec::new();
    for track in &scan.tracks {
        let mut parts = track.usable.clone();
        for (index, path, _) in &track.repairable {
            let copy = scan.dir.join(recovered_file_name(track.track, *index));
            let length = repair_copy(path, &copy, format)?;
            parts.push(UsablePart {
                index: *index,
                path: copy,
                start_sample: u64::from(*index) * part_samples,
                length,
                origin: PartOrigin::Repaired,
            });
        }
        parts.sort_by_key(|p| p.start_sample);
        out.push((track.track, parts));
    }
    Ok(out)
}

/// Timeline ranges `[start, end)` not covered by `parts` up to `total`.
pub fn gaps(parts: &[UsablePart], total: u64) -> Vec<(u64, u64)> {
    let mut sorted: Vec<&UsablePart> = parts.iter().collect();
    sorted.sort_by_key(|p| p.start_sample);
    let mut out = Vec::new();
    let mut cursor = 0u64;
    for part in sorted {
        if part.start_sample > cursor {
            out.push((cursor, part.start_sample));
        }
        cursor = cursor.max(part.start_sample + part.length);
    }
    if total > cursor {
        out.push((cursor, total));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::manifest::{mark_finished, ManifestTrack};
    use crate::capture::CaptureMode;
    use hound::WavWriter;

    fn manifest(dir: &Path, part_seconds: u32) -> SessionManifest {
        let mut m = SessionManifest::new(
            "s1",
            "2026-12-12 10:00:00",
            CaptureMode::MicAndSystem,
            TrackKind::ALL
                .iter()
                .map(|k| ManifestTrack {
                    kind: *k,
                    source: k.key().into(),
                    device_label: k.speaker_label().into(),
                })
                .collect(),
        );
        m.sample_rate = 1_000;
        m.part_seconds = part_seconds;
        m.write(dir).expect("manifest");
        m
    }

    fn wav(path: &Path, rate: u32, len: usize) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = WavWriter::create(path, spec).expect("create");
        for i in 0..len {
            w.write_sample((i % 100) as i16).expect("write");
        }
        w.finalize().expect("finalize");
    }

    /// A `.part` whose header says 0 samples but holds `len` of them.
    fn stale_part(path: &Path, rate: u32, len: usize) {
        wav(path, rate, 0);
        let mut bytes = std::fs::read(path).expect("read");
        for i in 0..len {
            bytes.extend_from_slice(&((i % 50) as i16).to_le_bytes());
        }
        std::fs::write(path, bytes).expect("write");
    }

    #[test]
    fn interrupted_session_is_classified_and_repaired_from_copies() {
        let dir = tempfile::tempdir().expect("tempdir");
        let d = dir.path();
        manifest(d, 1); // parts of 1 000 samples
        wav(&d.join("mic_0000.wav"), 1_000, 1_000);
        stale_part(&d.join("mic_0001.part"), 1_000, 420);
        wav(&d.join("system_0000.wav"), 1_000, 1_000);
        std::fs::write(d.join("system_0001.part"), b"garbage").expect("junk");
        let original = std::fs::read(d.join("mic_0001.part")).expect("read");

        let scan = scan_session(d).expect("scan");
        let mic = &scan.tracks[0];
        assert_eq!(mic.track, TrackKind::Mic);
        assert_eq!(mic.usable.len(), 1);
        assert_eq!(mic.repairable.len(), 1);
        assert_eq!(mic.repairable[0].2, 420);
        let system = &scan.tracks[1];
        assert_eq!(system.unreadable, vec![d.join("system_0001.part")]);
        assert_eq!(scan.length_samples(), 1_420);
        assert!(scan.has_audio());

        let repaired = repair_session(&scan).expect("repair");
        let (_, mic_parts) = &repaired[0];
        assert_eq!(mic_parts.len(), 2);
        assert_eq!(mic_parts[1].origin, PartOrigin::Repaired);
        assert_eq!(mic_parts[1].start_sample, 1_000);
        assert_eq!(mic_parts[1].length, 420);
        assert!(d.join("mic_0001.recovered.wav").exists());
        assert_eq!(
            std::fs::read(d.join("mic_0001.part")).expect("read"),
            original
        );
        assert!(
            d.join("system_0001.part").exists(),
            "unknown files are kept"
        );

        // A second scan prefers the existing copy and repairs nothing again.
        let again = scan_session(d).expect("rescan");
        assert!(again.tracks[0].repairable.is_empty());
        assert_eq!(again.tracks[0].usable.len(), 2);
    }

    #[test]
    fn flushed_open_parts_are_used_directly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let d = dir.path();
        manifest(d, 1);
        wav(&d.join("mic_0000.part"), 1_000, 300);
        let scan = scan_session(d).expect("scan");
        assert_eq!(scan.tracks[0].usable[0].origin, PartOrigin::OpenConsistent);
        assert_eq!(scan.tracks[0].usable[0].length, 300);
    }

    #[test]
    fn only_unfinished_sessions_are_offered() {
        let root = tempfile::tempdir().expect("tempdir");
        for name in ["a", "b", "c"] {
            std::fs::create_dir(root.path().join(name)).expect("dir");
        }
        manifest(&root.path().join("a"), 1);
        manifest(&root.path().join("b"), 1);
        mark_finished(&root.path().join("b"), Some(3)).expect("mark");
        // "c" has no manifest: not a session.
        assert_eq!(find_unfinished(root.path()), vec![root.path().join("a")]);
        assert!(find_unfinished(&root.path().join("missing")).is_empty());
    }

    #[test]
    fn unfinished_sessions_are_found_in_both_layouts() {
        let root = tempfile::tempdir().expect("tempdir");
        let legacy = sessions_root(root.path()).join("20261212-100000-7");
        let current = root.path().join("2026-12-13_1405_k3f9x2");
        let done = root.path().join("2026-12-13_1406_aaaaaa");
        let stray = root.path().join("not-a-recording");
        for dir in [&legacy, &current, &done, &stray] {
            std::fs::create_dir_all(dir).expect("dir");
            manifest(dir, 1);
        }
        mark_finished(&done, Some(1)).expect("mark");
        assert_eq!(find_unfinished_sessions(root.path()), vec![legacy, current]);
        assert!(find_unfinished_sessions(&root.path().join("missing")).is_empty());
    }

    #[test]
    fn gaps_cover_missing_ranges() {
        let part = |start, length| UsablePart {
            index: 0,
            path: PathBuf::new(),
            start_sample: start,
            length,
            origin: PartOrigin::Closed,
        };
        assert_eq!(
            gaps(&[part(0, 100), part(200, 100)], 500),
            vec![(100, 200), (300, 500)]
        );
        assert_eq!(gaps(&[], 10), vec![(0, 10)]);
        assert!(gaps(&[part(0, 10)], 10).is_empty());
    }
}
