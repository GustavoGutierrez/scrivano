//! Reading the parts of a track back, building the listening mix and the Whisper input.
//!
//! Everything streams part by part: a one-hour session is never loaded at 48 kHz.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use hound::{WavReader, WavWriter};

use super::mix::{from_pcm16, mix_tracks, to_pcm16};
use super::resample::{Decimator, FACTOR, TAPS};
use super::wavfile::ExpectedFormat;
use super::{TrackKind, SAMPLE_RATE};

/// One stored part of a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartRef {
    pub path: PathBuf,
    pub start_sample: u64,
    pub length: u64,
}

/// A track as a list of parts on the timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackSource {
    pub track: TrackKind,
    pub parts: Vec<PartRef>,
}

impl TrackSource {
    /// Timeline end of the last part.
    pub fn end_sample(&self) -> u64 {
        self.parts
            .iter()
            .map(|p| p.start_sample + p.length)
            .max()
            .unwrap_or(0)
    }
}

struct Current {
    reader: WavReader<BufReader<File>>,
    end: u64,
}

/// Sequential reader over the parts of a track; gaps read as silence.
pub struct TrackReader {
    pending: VecDeque<PartRef>,
    current: Option<Current>,
    position: u64,
    end: u64,
}

impl TrackReader {
    pub fn new(source: &TrackSource) -> Self {
        let mut parts = source.parts.clone();
        parts.sort_by_key(|p| p.start_sample);
        Self {
            end: source.end_sample(),
            pending: parts.into(),
            current: None,
            position: 0,
        }
    }

    pub fn end(&self) -> u64 {
        self.end
    }

    /// Fills `out` from the current position (silence where no part covers it). Returns
    /// how many samples were produced; 0 once the end of the track is reached.
    pub fn read(&mut self, out: &mut [f32]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < out.len() && self.position < self.end {
            if self
                .current
                .as_ref()
                .is_some_and(|c| self.position >= c.end)
            {
                self.current = None;
            }
            if self.current.is_none() {
                // Skip parts already behind the cursor (overlaps never happen in practice).
                while self
                    .pending
                    .front()
                    .is_some_and(|p| p.start_sample + p.length <= self.position)
                {
                    self.pending.pop_front();
                }
                if let Some(next) = self.pending.front() {
                    if next.start_sample <= self.position {
                        let part = self
                            .pending
                            .pop_front()
                            .ok_or_else(|| io::Error::other("part"))?;
                        let mut reader = WavReader::open(&part.path).map_err(io::Error::other)?;
                        let skip = self.position - part.start_sample;
                        if skip > 0 {
                            reader.seek(skip as u32).map_err(io::Error::other)?;
                        }
                        self.current = Some(Current {
                            reader,
                            end: part.start_sample + part.length,
                        });
                    }
                }
            }
            match self.current.as_mut() {
                Some(current) => {
                    let want = (out.len() - filled).min((current.end - self.position) as usize);
                    let mut got = 0;
                    for sample in current.reader.samples::<i16>().take(want) {
                        out[filled + got] = from_pcm16(sample.map_err(io::Error::other)?);
                        got += 1;
                    }
                    if got < want {
                        // Shorter file than registered: treat the rest as a gap.
                        current.end = self.position + got as u64;
                    }
                    filled += got;
                    self.position += got as u64;
                }
                None => {
                    let next_start = self
                        .pending
                        .front()
                        .map(|p| p.start_sample)
                        .unwrap_or(self.end);
                    let want = (out.len() - filled).min((next_start - self.position) as usize);
                    out[filled..filled + want].fill(0.0);
                    filled += want;
                    self.position += want as u64;
                }
            }
        }
        Ok(filled)
    }
}

/// PCM16 mono format of the session files.
pub fn session_format() -> ExpectedFormat {
    ExpectedFormat {
        sample_rate: SAMPLE_RATE,
        channels: 1,
        bits_per_sample: 16,
    }
}

/// Writes the listening mix of `tracks` to `out_path` (via a temporary file, fsynced and
/// renamed). With a single track the mix is that track at full level. Returns the number
/// of samples written.
pub fn write_mix(tracks: &[TrackSource], out_path: &Path) -> io::Result<u64> {
    let total = tracks
        .iter()
        .map(TrackSource::end_sample)
        .max()
        .unwrap_or(0);
    let tmp = out_path.with_extension("wav.tmp");
    let file = File::create(&tmp)?;
    let sync = file.try_clone()?;
    let mut writer = WavWriter::new(io::BufWriter::new(file), session_format().spec())
        .map_err(io::Error::other)?;
    let mut readers: Vec<TrackReader> = tracks.iter().map(TrackReader::new).collect();
    const CHUNK: usize = 48_000;
    let mut a = vec![0.0f32; CHUNK];
    let mut b = vec![0.0f32; CHUNK];
    let mut mixed = Vec::with_capacity(CHUNK);
    let mut written = 0u64;
    while written < total {
        let want = CHUNK.min((total - written) as usize);
        a[..want].fill(0.0);
        b[..want].fill(0.0);
        match readers.as_mut_slice() {
            [one] => {
                one.read(&mut a[..want])?;
                mixed.clear();
                mixed.extend_from_slice(&a[..want]);
            }
            [first, second, ..] => {
                first.read(&mut a[..want])?;
                second.read(&mut b[..want])?;
                mix_tracks(&a[..want], &b[..want], &mut mixed);
            }
            [] => break,
        }
        for s in &mixed {
            writer
                .write_sample(to_pcm16(*s))
                .map_err(io::Error::other)?;
        }
        written += want as u64;
    }
    writer.finalize().map_err(io::Error::other)?;
    sync.sync_all()?;
    std::fs::rename(&tmp, out_path)?;
    Ok(written)
}

/// Listening copy of a single track, next to its parts (built on demand by the player
/// for "Micrófono" / "Sistema"; deleted with the recording).
pub fn isolated_track_path(session_dir: &Path, track: TrackKind) -> PathBuf {
    session_dir.join(format!("pista_{}.wav", track.key()))
}

/// Writes one track alone (full level, gaps as silence) as a listenable WAV.
pub fn write_isolated_track(source: &TrackSource, out_path: &Path) -> io::Result<u64> {
    write_mix(std::slice::from_ref(source), out_path)
}

/// Folder holding the parts of `source` (where its isolated copy goes).
pub fn session_dir_of(source: &TrackSource) -> Option<PathBuf> {
    source
        .parts
        .first()
        .and_then(|p| p.path.parent())
        .map(Path::to_path_buf)
}

/// A track converted for Whisper (16 kHz) plus its loudest sample (to skip silent tracks).
#[derive(Debug, Clone, Default)]
pub struct WhisperInput {
    pub samples: Vec<f32>,
    pub peak: f32,
}

/// Reads a whole track and converts it to 16 kHz with the anti-alias filter. Stops early
/// (returning what was read) when `cancel` is set.
pub fn read_track_16k(source: &TrackSource, cancel: &AtomicBool) -> io::Result<WhisperInput> {
    let mut reader = TrackReader::new(source);
    let mut decimator = Decimator::new();
    let mut out = Vec::with_capacity((reader.end() as usize) / FACTOR + TAPS);
    let mut buf = vec![0.0f32; 48_000];
    let mut peak = 0.0f32;
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for s in &buf[..n] {
            peak = peak.max(s.abs());
        }
        decimator.process(&buf[..n], &mut out);
    }
    decimator.process(&[0.0; TAPS], &mut out);
    let delay = Decimator::delay_out_samples();
    let wanted = (reader.end() as usize).div_ceil(FACTOR);
    let samples = out.into_iter().skip(delay).take(wanted).collect();
    Ok(WhisperInput { samples, peak })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(path: &Path, value: f32, len: usize) {
        let mut w = WavWriter::create(path, session_format().spec()).expect("create");
        for _ in 0..len {
            w.write_sample(to_pcm16(value)).expect("write");
        }
        w.finalize().expect("finalize");
    }

    fn part(dir: &Path, name: &str, start: u64, value: f32, len: usize) -> PartRef {
        let path = dir.join(name);
        wav(&path, value, len);
        PartRef {
            path,
            start_sample: start,
            length: len as u64,
        }
    }

    fn read_all(path: &Path) -> Vec<f32> {
        WavReader::open(path)
            .expect("open")
            .into_samples::<i16>()
            .map(|s| from_pcm16(s.expect("sample")))
            .collect()
    }

    #[test]
    fn isolated_track_is_the_track_alone_at_full_level() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = TrackSource {
            track: TrackKind::System,
            parts: vec![
                part(dir.path(), "system_0000.wav", 0, 0.5, 100),
                part(dir.path(), "system_0001.wav", 150, -0.25, 50),
            ],
        };
        let session = session_dir_of(&source).expect("dir");
        assert_eq!(session, dir.path());
        let out = isolated_track_path(&session, TrackKind::System);
        assert_eq!(out, dir.path().join("pista_system.wav"));
        assert_eq!(write_isolated_track(&source, &out).expect("write"), 200);
        let samples = read_all(&out);
        assert_eq!(samples.len(), 200);
        assert!((samples[0] - 0.5).abs() < 1e-3, "not halved like the mix");
        assert_eq!(samples[120], 0.0, "gap is silence");
        assert!((samples[199] + 0.25).abs() < 1e-3);
        assert!(!dir.path().join("pista_system.wav.tmp").exists());
        assert_eq!(
            session_dir_of(&TrackSource {
                track: TrackKind::Mic,
                parts: Vec::new()
            }),
            None
        );
    }

    #[test]
    fn reader_crosses_parts_and_fills_gaps_with_silence() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = TrackSource {
            track: TrackKind::Mic,
            parts: vec![
                part(dir.path(), "b.wav", 150, 0.5, 50),
                part(dir.path(), "a.wav", 0, 0.25, 100),
            ],
        };
        let mut reader = TrackReader::new(&source);
        assert_eq!(reader.end(), 200);
        let mut out = vec![9.0f32; 64];
        let mut all = Vec::new();
        loop {
            let n = reader.read(&mut out).expect("read");
            if n == 0 {
                break;
            }
            all.extend_from_slice(&out[..n]);
        }
        assert_eq!(all.len(), 200);
        assert!((all[99] - 0.25).abs() < 1e-3);
        assert!(
            all[100..150].iter().all(|s| *s == 0.0),
            "gap reads as silence"
        );
        assert!((all[199] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn mix_halves_both_tracks_and_keeps_the_longest_length() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mic = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part(dir.path(), "m.wav", 0, 0.4, 1_000)],
        };
        let system = TrackSource {
            track: TrackKind::System,
            parts: vec![part(dir.path(), "s.wav", 500, 0.8, 1_000)],
        };
        let out = dir.path().join("grabacion_1.wav");
        assert_eq!(write_mix(&[mic, system], &out).expect("mix"), 1_500);
        let samples = read_all(&out);
        assert_eq!(samples.len(), 1_500);
        assert!((samples[0] - 0.2).abs() < 1e-3, "mic only");
        assert!((samples[700] - 0.6).abs() < 1e-3, "both");
        assert!((samples[1_400] - 0.4).abs() < 1e-3, "system only");
        assert!(!dir.path().join("grabacion_1.wav.tmp").exists());
    }

    #[test]
    fn single_track_mix_keeps_full_level() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mic = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part(dir.path(), "m.wav", 0, 0.4, 100)],
        };
        let out = dir.path().join("mix.wav");
        write_mix(&[mic], &out).expect("mix");
        assert!((read_all(&out)[50] - 0.4).abs() < 1e-3);
    }

    #[test]
    fn whisper_input_is_16_khz_and_reports_the_peak() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part(dir.path(), "m.wav", 0, 0.3, 48_000)],
        };
        let cancel = AtomicBool::new(false);
        let input = read_track_16k(&source, &cancel).expect("read");
        assert_eq!(input.samples.len(), 16_000);
        assert!((input.peak - 0.3).abs() < 1e-3);
        assert!((input.samples[8_000] - 0.3).abs() < 1e-2, "DC passes");
        cancel.store(true, Ordering::Relaxed);
        assert!(
            read_track_16k(&source, &cancel)
                .expect("read")
                .samples
                .len()
                < 16_000
        );
    }
}
