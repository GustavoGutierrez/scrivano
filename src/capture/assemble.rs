//! Reading the parts of a track back, building the listening mix and the Whisper input.
//!
//! Everything streams part by part: a one-hour session is never loaded at 48 kHz.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use hound::{WavReader, WavWriter};

use super::loudness::{self, ClarityEq, LevelMeter, PeakLimiter, TrackConditioner};
use super::mix::{from_pcm16, sum_with_gains, to_pcm16};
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

/// Active speech level of a track (one streaming pass over its parts).
pub fn measure_track_level(source: &TrackSource) -> io::Result<Option<f32>> {
    measure_track_level_with(source, false)
}

/// Same, as the mix hears it: after the [`ClarityEq`] when `clarity` is on.
fn measure_track_level_with(source: &TrackSource, clarity: bool) -> io::Result<Option<f32>> {
    let mut reader = TrackReader::new(source);
    let mut meter = LevelMeter::new(SAMPLE_RATE);
    let mut eq = clarity.then(|| ClarityEq::new(SAMPLE_RATE));
    let mut buf = vec![0.0f32; 48_000];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if let Some(eq) = &mut eq {
            eq.process(&mut buf[..n]);
        }
        meter.push(&buf[..n]);
    }
    Ok(meter.active_level_dbfs())
}

/// Writes the listening mix of `tracks` to `out_path` (via a temporary file, fsynced and
/// renamed). Each track is brought to the same speech level, the tracks are summed and the
/// sum is peak-limited at −1 dBFS ([`loudness`]); a single track gets the same treatment.
/// The parts themselves are only read. Returns the number of samples written.
/// The microphone track gets the "Voz más clara" equalizer when the user turned it on
/// ([`loudness::voice_clarity`]).
pub fn write_mix(tracks: &[TrackSource], out_path: &Path) -> io::Result<u64> {
    write_mix_with(tracks, out_path, loudness::voice_clarity())
}

/// [`write_mix`] with an explicit "Voz más clara" choice (applied to the microphone only).
pub fn write_mix_with(tracks: &[TrackSource], out_path: &Path, clarity: bool) -> io::Result<u64> {
    let total = tracks
        .iter()
        .map(TrackSource::end_sample)
        .max()
        .unwrap_or(0);
    let mut conditioners = tracks
        .iter()
        .map(|t| {
            let clear = clarity && t.track == TrackKind::Mic;
            measure_track_level_with(t, clear)
                .map(|l| TrackConditioner::with_clarity(l, SAMPLE_RATE, clear))
        })
        .collect::<io::Result<Vec<TrackConditioner>>>()?;
    let gains = vec![1.0f32; tracks.len()];
    let tmp = out_path.with_extension("wav.tmp");
    let file = File::create(&tmp)?;
    let sync = file.try_clone()?;
    let mut writer = WavWriter::new(io::BufWriter::new(file), session_format().spec())
        .map_err(io::Error::other)?;
    let mut readers: Vec<TrackReader> = tracks.iter().map(TrackReader::new).collect();
    const CHUNK: usize = 48_000;
    let mut bufs = vec![vec![0.0f32; CHUNK]; readers.len()];
    let mut summed = Vec::with_capacity(CHUNK);
    let mut limited = Vec::with_capacity(CHUNK);
    let mut limiter = PeakLimiter::new(SAMPLE_RATE);
    // The limiter's look-ahead delays its output: drop that many leading samples and
    // flush them at the end so the mix stays aligned with the tracks.
    let mut skip = limiter.latency();
    let mut read = 0u64;
    let mut written = 0u64;
    let mut write = |samples: &[f32], written: &mut u64| -> io::Result<()> {
        for s in samples {
            if *written >= total {
                break;
            }
            writer
                .write_sample(to_pcm16(*s))
                .map_err(io::Error::other)?;
            *written += 1;
        }
        Ok(())
    };
    while read < total && !readers.is_empty() {
        let want = CHUNK.min((total - read) as usize);
        for (reader, buf) in readers.iter_mut().zip(bufs.iter_mut()) {
            buf[..want].fill(0.0);
            reader.read(&mut buf[..want])?;
        }
        for (conditioner, buf) in conditioners.iter_mut().zip(bufs.iter_mut()) {
            conditioner.process(&mut buf[..want]);
        }
        let views: Vec<&[f32]> = bufs.iter().map(|b| &b[..want]).collect();
        sum_with_gains(&views, &gains, &mut summed);
        limited.clear();
        limiter.process(&summed, &mut limited);
        let dropped = skip.min(limited.len());
        skip -= dropped;
        write(&limited[dropped..], &mut written)?;
        read += want as u64;
    }
    limited.clear();
    limiter.flush(&mut limited);
    write(&limited, &mut written)?;
    writer.finalize().map_err(io::Error::other)?;
    sync.sync_all()?;
    std::fs::rename(&tmp, out_path)?;
    Ok(written)
}

/// Listening copy of a single track, next to its parts (built on demand by the player
/// for "Micrófono" / "Sistema"; deleted with the recording). Level-normalized since 2.0.1,
/// hence the new name: copies made before (`pista_<track>.wav`) are never reused.
pub fn isolated_track_path(session_dir: &Path, track: TrackKind) -> PathBuf {
    session_dir.join(format!("escucha_{}.wav", track.key()))
}

/// Name of the full-level copies written by 2.0.0 (still deleted with the recording).
pub fn legacy_isolated_track_path(session_dir: &Path, track: TrackKind) -> PathBuf {
    session_dir.join(format!("pista_{}.wav", track.key()))
}

/// Writes one track alone (brought to the target level, gaps as silence) as a listenable
/// WAV.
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

    fn part_of(dir: &Path, name: &str, start: u64, samples: &[f32]) -> PartRef {
        let path = dir.join(name);
        let mut w = WavWriter::create(&path, session_format().spec()).expect("create");
        for s in samples {
            w.write_sample(to_pcm16(*s)).expect("write");
        }
        w.finalize().expect("finalize");
        PartRef {
            path,
            start_sample: start,
            length: samples.len() as u64,
        }
    }

    /// A tone at `dbfs` RMS.
    fn tone(dbfs: f32, secs: f32) -> Vec<f32> {
        let amp = 10f32.powf(dbfs / 20.0) * std::f32::consts::SQRT_2;
        (0..(secs * SAMPLE_RATE as f32) as usize)
            .map(|i| amp * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48_000.0).sin())
            .collect()
    }

    fn rms_dbfs(samples: &[f32]) -> f32 {
        let (_, rms) = super::super::level::peak_and_rms(samples);
        super::super::level::amplitude_to_dbfs(rms)
    }

    fn read_all(path: &Path) -> Vec<f32> {
        WavReader::open(path)
            .expect("open")
            .into_samples::<i16>()
            .map(|s| from_pcm16(s.expect("sample")))
            .collect()
    }

    #[test]
    fn isolated_track_is_the_track_alone_brought_to_the_target_level() {
        let dir = tempfile::tempdir().expect("tempdir");
        let quiet = tone(-42.0, 1.0);
        let source = TrackSource {
            track: TrackKind::System,
            parts: vec![
                part_of(dir.path(), "system_0000.wav", 0, &quiet),
                part_of(dir.path(), "system_0001.wav", 72_000, &quiet),
            ],
        };
        let session = session_dir_of(&source).expect("dir");
        assert_eq!(session, dir.path());
        let out = isolated_track_path(&session, TrackKind::System);
        assert_eq!(out, dir.path().join("escucha_system.wav"));
        assert_eq!(write_isolated_track(&source, &out).expect("write"), 120_000);
        let samples = read_all(&out);
        assert_eq!(samples.len(), 120_000);
        let level = rms_dbfs(&samples[1_000..47_000]);
        assert!((level - loudness::TARGET_DBFS).abs() < 1.0, "level {level}");
        assert!(
            samples[50_000..70_000].iter().all(|s| *s == 0.0),
            "gap is silence"
        );
        assert!(!dir.path().join("escucha_system.wav.tmp").exists());
        assert_eq!(
            session_dir_of(&TrackSource {
                track: TrackKind::Mic,
                parts: Vec::new()
            }),
            None
        );
    }

    #[test]
    fn raw_parts_are_never_changed_by_the_mix() {
        let dir = tempfile::tempdir().expect("tempdir");
        let quiet = tone(-42.0, 1.0);
        let mic = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part_of(dir.path(), "mic_0000.wav", 0, &quiet)],
        };
        let before = std::fs::read(dir.path().join("mic_0000.wav")).expect("read");
        write_mix(&[mic], &dir.path().join("mix.wav")).expect("mix");
        let after = std::fs::read(dir.path().join("mic_0000.wav")).expect("read");
        assert_eq!(before, after);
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
    fn quiet_mic_and_loud_system_both_reach_the_target_and_keep_the_longest_length() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Measured on a real session: mic speech ~ −42 dBFS, system ~ −14 dBFS.
        let mic = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part_of(dir.path(), "m.wav", 0, &tone(-42.0, 1.0))],
        };
        let system = TrackSource {
            track: TrackKind::System,
            parts: vec![part_of(dir.path(), "s.wav", 72_000, &tone(-14.0, 1.0))],
        };
        let out = dir.path().join("grabacion_1.wav");
        assert_eq!(write_mix(&[mic, system], &out).expect("mix"), 120_000);
        let samples = read_all(&out);
        assert_eq!(samples.len(), 120_000);
        let mic_level = rms_dbfs(&samples[1_000..47_000]);
        let system_level = rms_dbfs(&samples[73_000..119_000]);
        assert!(
            (mic_level - loudness::TARGET_DBFS).abs() < 3.0,
            "mic {mic_level}"
        );
        assert!(
            (system_level - loudness::TARGET_DBFS).abs() < 3.0,
            "system {system_level}"
        );
        assert!(samples[50_000..70_000].iter().all(|s| *s == 0.0));
        assert!(!dir.path().join("grabacion_1.wav.tmp").exists());
    }

    #[test]
    fn mix_peaks_never_exceed_the_limiter_ceiling() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Both tracks loud at the same time: the sum would clip without the limiter.
        let mic = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part_of(dir.path(), "m.wav", 0, &tone(-3.0, 1.0))],
        };
        let system = TrackSource {
            track: TrackKind::System,
            parts: vec![part_of(dir.path(), "s.wav", 0, &tone(-3.0, 1.0))],
        };
        let out = dir.path().join("mix.wav");
        write_mix(&[mic, system], &out).expect("mix");
        let peak = read_all(&out).iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak <= loudness::ceiling() + 1e-3, "peak {peak}");
    }

    #[test]
    fn single_track_mix_is_normalized_too() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mic = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part_of(dir.path(), "m.wav", 0, &tone(-40.0, 1.0))],
        };
        let out = dir.path().join("mix.wav");
        write_mix(&[mic], &out).expect("mix");
        let level = rms_dbfs(&read_all(&out)[1_000..47_000]);
        assert!((level - loudness::TARGET_DBFS).abs() < 1.0, "level {level}");
    }

    /// A 3 kHz tone (where the clarity lift peaks) of `secs` at `dbfs`.
    fn presence_tone(dbfs: f32, secs: f32) -> Vec<f32> {
        let amp = 10f32.powf(dbfs / 20.0) * std::f32::consts::SQRT_2;
        (0..(secs * SAMPLE_RATE as f32) as usize)
            .map(|i| amp * (2.0 * std::f32::consts::PI * 3_000.0 * i as f32 / 48_000.0).sin())
            .collect()
    }

    #[test]
    fn voice_clarity_changes_only_the_microphone_track() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Speech-band body plus a weak presence component on both tracks.
        let mut signal = tone(-40.0, 2.0);
        for (s, p) in signal.iter_mut().zip(presence_tone(-60.0, 2.0)) {
            *s += p;
        }
        let source = |name: &str, track| TrackSource {
            track,
            parts: vec![part_of(dir.path(), name, 0, &signal)],
        };
        let presence_db = |path: &Path| {
            let samples = read_all(path);
            let w = 2.0 * std::f32::consts::PI * 3_000.0 / 48_000.0;
            let (mut i, mut q) = (0.0f64, 0.0f64);
            for (k, s) in samples[24_000..72_000].iter().enumerate() {
                i += f64::from(s * (w * k as f32).cos());
                q += f64::from(s * (w * k as f32).sin());
            }
            20.0 * ((i * i + q * q).sqrt() / 24_000.0).log10()
        };
        let mic = |n| source(n, TrackKind::Mic);
        let plain = dir.path().join("plain.wav");
        let clear = dir.path().join("clear.wav");
        write_mix_with(&[mic("a.wav")], &plain, false).expect("mix");
        write_mix_with(&[mic("b.wav")], &clear, true).expect("mix");
        let lift = presence_db(&clear) - presence_db(&plain);
        assert!(lift > 5.0, "mic presence lifted by {lift} dB");

        let system = |n| source(n, TrackKind::System);
        let plain = dir.path().join("sys_plain.wav");
        let clear = dir.path().join("sys_clear.wav");
        write_mix_with(&[system("c.wav")], &plain, false).expect("mix");
        write_mix_with(&[system("d.wav")], &clear, true).expect("mix");
        assert_eq!(read_all(&plain), read_all(&clear), "system audio untouched");
    }

    #[test]
    fn voice_clarity_is_off_unless_the_user_turns_it_on() {
        // Never toggled in tests: other mix tests run in parallel and read it.
        assert!(!loudness::voice_clarity());
    }

    #[test]
    fn a_silent_track_is_not_amplified() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mic = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part(dir.path(), "m.wav", 0, 0.0005, 48_000)],
        };
        let out = dir.path().join("mix.wav");
        write_mix(&[mic], &out).expect("mix");
        assert!(read_all(&out).iter().all(|s| s.abs() < 0.001));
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
