//! Durable per-track storage in WAV parts (spec §4.6).
//!
//! Samples are written at their timeline position: whatever lies between the last written
//! sample and a new block is filled (zeros for real gaps, the last value for the one-sample
//! steps of the drift correction), and samples before the written end are dropped. Each
//! part covers exactly `part_samples` positions, so parts of both tracks line up.
//!
//! Closing a part: hound finalizes the header, the file is fsynced, renamed from `.part`
//! to `.wav` and reported as a [`ClosedPart`] (the writer thread registers it in SQLite).
//! [`PartWriter::flush`] rewrites the header of the open part periodically, which keeps a
//! crash from losing more than the last few seconds.

use std::fs::File;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use hound::WavWriter;

use super::manifest::part_file_name;
use super::mix::to_pcm16;
use super::wavfile::ExpectedFormat;
use super::TrackKind;

/// Gaps up to this many samples repeat the last value instead of inserting silence.
pub const HOLD_FILL_MAX: u64 = 8;

/// A part that is complete on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedPart {
    pub track: TrackKind,
    pub index: u32,
    pub path: PathBuf,
    /// Timeline position of its first sample.
    pub start_sample: u64,
    pub length: u64,
    pub sample_rate: u32,
    /// FNV-1a 64 of the PCM data (cheap integrity check).
    pub hash: String,
}

/// 64-bit FNV-1a, enough to notice a damaged or swapped part.
#[derive(Debug, Clone, Copy)]
pub struct Fnv1a(u64);

impl Default for Fnv1a {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv1a {
    pub fn update(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub fn hex(&self) -> String {
        format!("fnv1a64:{:016x}", self.0)
    }
}

struct OpenPart {
    index: u32,
    path: PathBuf,
    writer: WavWriter<BufWriter<File>>,
    /// Second handle on the same file, used to fsync after hound finalizes.
    sync: File,
    start: u64,
    len: u64,
    hash: Fnv1a,
}

/// Writes one track into parts. Not thread-safe; owned by the track's writer thread.
pub struct PartWriter {
    dir: PathBuf,
    track: TrackKind,
    format: ExpectedFormat,
    part_samples: u64,
    open: Option<OpenPart>,
    written: u64,
    last: i16,
    closed: Vec<ClosedPart>,
    filled: u64,
    dropped: u64,
}

/// Result of a finished track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackFiles {
    pub parts: Vec<ClosedPart>,
    /// Timeline length covered by the parts.
    pub samples: u64,
    /// Samples synthesized to fill gaps (diagnostics).
    pub filled: u64,
    /// Overlapping samples dropped (diagnostics).
    pub dropped: u64,
}

impl PartWriter {
    pub fn new(dir: &Path, track: TrackKind, format: ExpectedFormat, part_samples: u64) -> Self {
        Self {
            dir: dir.to_path_buf(),
            track,
            format,
            part_samples: part_samples.max(1),
            open: None,
            written: 0,
            last: 0,
            closed: Vec::new(),
            filled: 0,
            dropped: 0,
        }
    }

    /// Next timeline position to be written (= samples covered so far).
    pub fn written(&self) -> u64 {
        self.written
    }

    pub fn track(&self) -> TrackKind {
        self.track
    }

    /// Writes `samples` at timeline `position`. Returns the parts closed meanwhile.
    pub fn write_at(&mut self, position: u64, samples: &[f32]) -> io::Result<Vec<ClosedPart>> {
        let mut closed = Vec::new();
        let mut samples = samples;
        if position < self.written {
            let overlap = (self.written - position).min(samples.len() as u64) as usize;
            self.dropped += overlap as u64;
            samples = &samples[overlap..];
        } else if position > self.written {
            let gap = position - self.written;
            let fill = if gap <= HOLD_FILL_MAX { self.last } else { 0 };
            self.filled += gap;
            for _ in 0..gap {
                self.push(fill, &mut closed)?;
            }
        }
        for s in samples {
            self.push(to_pcm16(*s), &mut closed)?;
        }
        Ok(closed)
    }

    fn push(&mut self, sample: i16, closed: &mut Vec<ClosedPart>) -> io::Result<()> {
        if self.open.is_none() {
            self.open_part()?;
        }
        let Some(part) = self.open.as_mut() else {
            return Err(io::Error::other("part not open"));
        };
        part.writer.write_sample(sample).map_err(io::Error::other)?;
        part.hash.update(&sample.to_le_bytes());
        part.len += 1;
        self.written += 1;
        self.last = sample;
        if part.len >= self.part_samples {
            closed.push(self.close_part()?);
        }
        Ok(())
    }

    fn open_part(&mut self) -> io::Result<()> {
        let index = (self.written / self.part_samples) as u32;
        let path = self.dir.join(part_file_name(self.track, index, true));
        let file = File::create(&path)?;
        let sync = file.try_clone()?;
        let writer =
            WavWriter::new(BufWriter::new(file), self.format.spec()).map_err(io::Error::other)?;
        self.open = Some(OpenPart {
            index,
            path,
            writer,
            sync,
            start: self.written,
            len: 0,
            hash: Fnv1a::default(),
        });
        Ok(())
    }

    fn close_part(&mut self) -> io::Result<ClosedPart> {
        let Some(part) = self.open.take() else {
            return Err(io::Error::other("no open part"));
        };
        part.writer.finalize().map_err(io::Error::other)?;
        part.sync.sync_all()?;
        let final_path = self.dir.join(part_file_name(self.track, part.index, false));
        std::fs::rename(&part.path, &final_path)?;
        // Make the rename itself durable.
        if let Ok(dir) = File::open(&self.dir) {
            let _ = dir.sync_all();
        }
        let closed = ClosedPart {
            track: self.track,
            index: part.index,
            path: final_path,
            start_sample: part.start,
            length: part.len,
            sample_rate: self.format.sample_rate,
            hash: part.hash.hex(),
        };
        self.closed.push(closed.clone());
        Ok(closed)
    }

    /// Rewrites the header of the open part and flushes it (crash safety).
    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(part) = self.open.as_mut() {
            part.writer.flush().map_err(io::Error::other)?;
            part.sync.sync_data()?;
        }
        Ok(())
    }

    /// Closes the open part (if any) and returns every part written.
    pub fn finish(mut self) -> io::Result<TrackFiles> {
        if self.open.as_ref().is_some_and(|p| p.len > 0) {
            self.close_part()?;
        } else if let Some(part) = self.open.take() {
            // An empty part carries no audio: drop the file.
            drop(part.writer);
            let _ = std::fs::remove_file(&part.path);
        }
        Ok(TrackFiles {
            parts: std::mem::take(&mut self.closed),
            samples: self.written,
            filled: self.filled,
            dropped: self.dropped,
        })
    }

    /// Parts closed so far.
    pub fn closed_parts(&self) -> &[ClosedPart] {
        &self.closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::wavfile::{inspect, PartHealth};

    const FORMAT: ExpectedFormat = ExpectedFormat {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 16,
    };

    fn read(path: &Path) -> Vec<i16> {
        let reader = hound::WavReader::open(path).expect("valid wav");
        assert_eq!(reader.spec().sample_rate, 48_000);
        assert_eq!(reader.spec().channels, 1);
        assert_eq!(reader.spec().bits_per_sample, 16);
        reader.into_samples().map(|s| s.expect("sample")).collect()
    }

    #[test]
    fn blocks_rotate_into_parts_with_correct_headers_and_lengths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut w = PartWriter::new(dir.path(), TrackKind::Mic, FORMAT, 1_000);
        let mut closed = Vec::new();
        // 26 blocks of 96 samples = 2 496 samples → parts of 1000, 1000 and 496.
        for i in 0..26u64 {
            let block = vec![0.25f32; 96];
            closed.extend(w.write_at(i * 96, &block).expect("write"));
        }
        assert_eq!(closed.len(), 2, "two full parts closed while writing");
        assert!(dir.path().join("mic_0002.part").exists(), "tail still open");
        let files = w.finish().expect("finish");
        assert_eq!(files.samples, 2_496);
        let lens: Vec<u64> = files.parts.iter().map(|p| p.length).collect();
        assert_eq!(lens, vec![1_000, 1_000, 496]);
        let starts: Vec<u64> = files.parts.iter().map(|p| p.start_sample).collect();
        assert_eq!(starts, vec![0, 1_000, 2_000]);
        for part in &files.parts {
            assert!(part.path.extension().is_some_and(|e| e == "wav"));
            assert_eq!(read(&part.path).len() as u64, part.length);
            assert!(part.hash.starts_with("fnv1a64:"));
        }
        assert!(
            !dir.path().join("mic_0002.part").exists(),
            "renamed on close"
        );
        assert_eq!(read(&files.parts[0].path)[0], to_pcm16(0.25));
    }

    #[test]
    fn later_starting_track_is_padded_with_zeros() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut w = PartWriter::new(dir.path(), TrackKind::System, FORMAT, 10_000);
        // First block lands 37 ms (1 776 samples) after the origin.
        w.write_at(1_776, &[0.5; 100]).expect("write");
        let files = w.finish().expect("finish");
        let samples = read(&files.parts[0].path);
        assert_eq!(samples.len(), 1_876);
        assert!(samples[..1_776].iter().all(|s| *s == 0));
        assert_eq!(samples[1_776], to_pcm16(0.5));
        assert_eq!(files.filled, 1_776);
    }

    #[test]
    fn small_steps_hold_the_last_value_and_overlaps_are_dropped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut w = PartWriter::new(dir.path(), TrackKind::Mic, FORMAT, 10_000);
        w.write_at(0, &[0.5; 10]).expect("write");
        w.write_at(11, &[0.25; 10]).expect("one-sample step");
        w.write_at(20, &[0.75; 5]).expect("one-sample overlap");
        let files = w.finish().expect("finish");
        let samples = read(&files.parts[0].path);
        assert_eq!(samples.len(), 25);
        assert_eq!(samples[10], to_pcm16(0.5), "held value, not a click");
        assert_eq!(
            samples[20],
            to_pcm16(0.25),
            "overlapping sample keeps the first write"
        );
        assert_eq!(samples[21], to_pcm16(0.75));
        assert_eq!(files.dropped, 1);
    }

    #[test]
    fn flushed_open_part_survives_a_crash_as_a_complete_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut w = PartWriter::new(dir.path(), TrackKind::Mic, FORMAT, 10_000);
        w.write_at(0, &[0.1; 500]).expect("write");
        w.flush().expect("flush");
        let open = dir.path().join("mic_0000.part");
        assert_eq!(
            inspect(&open, FORMAT).expect("inspect"),
            PartHealth::Complete { samples: 500 }
        );
        // Simulated crash: the writer is leaked, never finalized.
        std::mem::forget(w);
        assert!(open.exists());
    }

    #[test]
    fn finishing_without_samples_leaves_no_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let w = PartWriter::new(dir.path(), TrackKind::Mic, FORMAT, 1_000);
        let files = w.finish().expect("finish");
        assert!(files.parts.is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 0);
    }

    #[test]
    fn fnv_hash_detects_changes() {
        let mut a = Fnv1a::default();
        a.update(b"hola");
        let mut b = Fnv1a::default();
        b.update(b"holb");
        assert_ne!(a.hex(), b.hex());
        assert_eq!(Fnv1a::default().hex(), "fnv1a64:cbf29ce484222325");
    }
}
