//! Exporting a recording's whole audio as one WAV file.
//!
//! * One track ("Solo micrófono" / "Solo sistema") is exported **losslessly**: the PCM
//!   bytes of its stored parts are copied as they are, in timeline order, with digital
//!   silence where no part covers the timeline (the same timeline [`TrackReader`] reads,
//!   so the file lines up with the transcript times). Nothing is decoded or converted:
//!   parts in different formats are refused instead.
//! * The mix ("Mezcla") is the listening file the player plays (`recording.wav`), copied
//!   as it is; when it is missing it is rebuilt with [`write_mix`].
//!
//! Everything streams with bounded memory, writes to a temporary file first and renames
//! it at the end, so a failed or cancelled export never leaves a half file behind.
//!
//! [`TrackReader`]: super::assemble::TrackReader

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use thiserror::Error;

use super::assemble::{write_mix, TrackSource};
use super::wavfile::parse_layout;

/// PCM integer samples (`WAVE_FORMAT_PCM`).
const FORMAT_PCM: u16 = 1;
/// IEEE float samples (`WAVE_FORMAT_IEEE_FLOAT`).
const FORMAT_FLOAT: u16 = 3;
/// Size of the canonical header this module writes.
const HEADER_LEN: u64 = 44;
/// Bytes read from the start of a part to find its `fmt ` and `data` chunks.
const HEADER_PROBE: u64 = 64 * 1024;
/// Copy buffer (bounded memory whatever the length of the recording).
const BUFFER_LEN: usize = 1024 * 1024;

/// Why an audio export failed (plain words in the interface language).
#[derive(Debug, Error)]
pub enum AudioExportError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{message}: {path}")]
    UnreadablePart { path: PathBuf, message: String },
    #[error("{message}: {path}")]
    FormatMismatch { path: PathBuf, message: String },
    #[error("{0}")]
    TooLarge(String),
    #[error("{0}")]
    NothingToExport(String),
    #[error("{0}")]
    Cancelled(String),
}

impl AudioExportError {
    fn unreadable(path: &Path) -> Self {
        Self::UnreadablePart {
            path: path.to_path_buf(),
            message: crate::tr!(
                es: "Una parte del audio no se pudo leer",
                en: "Part of the audio couldn't be read"
            )
            .to_string(),
        }
    }

    fn mismatch(path: &Path) -> Self {
        Self::FormatMismatch {
            path: path.to_path_buf(),
            message: crate::tr!(
                es: "Una parte del audio tiene otro formato y no se puede unir sin convertirla",
                en: "Part of the audio has another format and can't be joined without \
                     converting it"
            )
            .to_string(),
        }
    }

    fn too_large() -> Self {
        Self::TooLarge(
            crate::tr!(
                es: "El audio es demasiado largo para un solo archivo WAV (más de 4 GB)",
                en: "The audio is too long for a single WAV file (over 4 GB)"
            )
            .to_string(),
        )
    }

    fn nothing() -> Self {
        Self::NothingToExport(
            crate::tr!(
                es: "Esta grabación no tiene audio que exportar",
                en: "This recording has no audio to export"
            )
            .to_string(),
        )
    }

    fn cancelled() -> Self {
        Self::Cancelled(crate::tr!(es: "Exportación cancelada", en: "Export cancelled").to_string())
    }
}

/// Sample format of a WAV file, as stored in its `fmt ` chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmFormat {
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
}

impl PcmFormat {
    /// Bytes of one frame (one sample of every channel).
    pub fn block_align(&self) -> u64 {
        u64::from(self.channels) * u64::from(self.bits_per_sample / 8)
    }

    /// Byte value of digital silence (8-bit PCM is unsigned, centred on 128).
    fn silence_byte(&self) -> u8 {
        if self.format_tag == FORMAT_PCM && self.bits_per_sample == 8 {
            0x80
        } else {
            0
        }
    }
}

/// `true` when `frames` of `block_align` bytes fit in one RIFF/WAVE file (32-bit sizes).
pub fn fits_in_riff(frames: u64, block_align: u64) -> bool {
    frames
        .checked_mul(block_align)
        .and_then(|data| data.checked_add(HEADER_LEN - 8))
        .is_some_and(|riff| riff <= u64::from(u32::MAX))
}

/// Canonical 44-byte header for `data_len` bytes of `format`.
fn header(format: &PcmFormat, data_len: u32) -> [u8; 44] {
    let block_align = format.block_align() as u16;
    let byte_rate = format.sample_rate * u32::from(block_align);
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(data_len + 36).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&format.format_tag.to_le_bytes());
    h[22..24].copy_from_slice(&format.channels.to_le_bytes());
    h[24..28].copy_from_slice(&format.sample_rate.to_le_bytes());
    h[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    h[32..34].copy_from_slice(&block_align.to_le_bytes());
    h[34..36].copy_from_slice(&format.bits_per_sample.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

/// Where the samples of one part are and how many whole frames it really holds.
struct PartData {
    format: PcmFormat,
    data_offset: u64,
    frames: u64,
}

/// Reads the header of a part. A part left with stale sizes (written up to a crash) is
/// read up to the end of the file, rounded down to whole frames.
fn read_part(path: &Path) -> Result<PartData, AudioExportError> {
    let mut file = File::open(path).map_err(|_| AudioExportError::unreadable(path))?;
    let file_len = file.metadata()?.len();
    let mut probe = Vec::new();
    (&mut file)
        .take(HEADER_PROBE)
        .read_to_end(&mut probe)
        .map_err(|_| AudioExportError::unreadable(path))?;
    let layout = parse_layout(&probe).ok_or_else(|| AudioExportError::unreadable(path))?;
    let format = PcmFormat {
        format_tag: layout.format_tag,
        channels: layout.channels,
        sample_rate: layout.sample_rate,
        bits_per_sample: layout.bits_per_sample,
    };
    let supported = matches!(format.format_tag, FORMAT_PCM | FORMAT_FLOAT)
        && format.channels > 0
        && format.bits_per_sample.is_multiple_of(8)
        && format.bits_per_sample > 0;
    if !supported {
        return Err(AudioExportError::unreadable(path));
    }
    let available = file_len.saturating_sub(layout.data_offset);
    let declared = u64::from(layout.declared_data_len);
    let data_len = if declared > 0 && declared <= available {
        declared
    } else {
        available
    };
    Ok(PartData {
        format,
        data_offset: layout.data_offset,
        frames: data_len / format.block_align(),
    })
}

/// Progress callback: (bytes written, bytes in total).
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64);

/// Bytes written so far, reported to the caller, and the cancel flag checked between
/// buffers.
struct Meter<'a, 'p> {
    written: u64,
    total: u64,
    progress: Progress<'p>,
    cancel: &'a AtomicBool,
}

impl Meter<'_, '_> {
    fn advance(&mut self, n: usize) {
        self.written += n as u64;
        (self.progress)(self.written, self.total);
    }

    fn check(&self) -> Result<(), AudioExportError> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(AudioExportError::cancelled())
        } else {
            Ok(())
        }
    }
}

/// Writes `len` bytes of `byte` (digital silence).
fn write_fill(
    out: &mut impl Write,
    byte: u8,
    mut len: u64,
    buf: &mut [u8],
    meter: &mut Meter<'_, '_>,
) -> Result<(), AudioExportError> {
    buf.fill(byte);
    while len > 0 {
        meter.check()?;
        let n = len.min(buf.len() as u64) as usize;
        out.write_all(&buf[..n])?;
        len -= n as u64;
        meter.advance(n);
    }
    Ok(())
}

/// Copies `len` bytes from `src` to `out`.
fn copy_bytes(
    src: &mut impl Read,
    out: &mut impl Write,
    mut len: u64,
    buf: &mut [u8],
    meter: &mut Meter<'_, '_>,
) -> Result<(), AudioExportError> {
    while len > 0 {
        meter.check()?;
        let n = len.min(buf.len() as u64) as usize;
        src.read_exact(&mut buf[..n])?;
        out.write_all(&buf[..n])?;
        len -= n as u64;
        meter.advance(n);
    }
    Ok(())
}

/// Runs `write` into a temporary file next to `out_path` and renames it on success
/// (removing it on failure or cancellation).
fn write_atomically<T>(
    out_path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<T, AudioExportError>,
) -> Result<T, AudioExportError> {
    let tmp = temp_path(out_path);
    let result = (|| {
        let file = File::create(&tmp)?;
        let mut out = BufWriter::with_capacity(BUFFER_LEN, file);
        let value = write(&mut out)?;
        let file = out.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        Ok(value)
    })();
    match result {
        Ok(value) => {
            std::fs::rename(&tmp, out_path)?;
            Ok(value)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn temp_path(out_path: &Path) -> PathBuf {
    let mut name = out_path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    out_path.with_file_name(name)
}

/// Exports one track as one WAV, bit-exact: the parts' samples in timeline order, gaps as
/// digital silence, ending at the track's last registered sample (like [`TrackReader`]).
/// Returns the number of frames written.
///
/// [`TrackReader`]: super::assemble::TrackReader
pub fn export_track_lossless(
    source: &TrackSource,
    out_path: &Path,
    progress: Progress<'_>,
    cancel: &AtomicBool,
) -> Result<u64, AudioExportError> {
    let mut parts = source.parts.clone();
    parts.sort_by_key(|p| p.start_sample);
    let datas = parts
        .iter()
        .map(|p| read_part(&p.path))
        .collect::<Result<Vec<_>, _>>()?;
    let Some(format) = datas.first().map(|d| d.format) else {
        return Err(AudioExportError::nothing());
    };
    if let Some((part, _)) = parts.iter().zip(&datas).find(|(_, d)| d.format != format) {
        return Err(AudioExportError::mismatch(&part.path));
    }
    let total_frames = source.end_sample();
    let block = format.block_align();
    if !fits_in_riff(total_frames, block) {
        return Err(AudioExportError::too_large());
    }
    let total = total_frames * block;
    write_atomically(out_path, |out| {
        out.write_all(&header(&format, total as u32))?;
        let mut buf = vec![0u8; BUFFER_LEN];
        let mut meter = Meter {
            written: 0,
            total,
            progress,
            cancel,
        };
        let mut position = 0u64;
        for (part, data) in parts.iter().zip(&datas) {
            let end = part.start_sample + part.length;
            if end <= position {
                // Entirely behind the cursor (overlaps never happen in practice).
                continue;
            }
            if part.start_sample > position {
                let gap = (part.start_sample - position) * block;
                write_fill(out, format.silence_byte(), gap, &mut buf, &mut meter)?;
                position = part.start_sample;
            }
            // Frames of this part from the cursor on; a file shorter than registered
            // leaves the rest of its slot to the silence below.
            let skip = position - part.start_sample;
            let frames = (end - position).min(data.frames.saturating_sub(skip));
            if frames > 0 {
                let mut file = BufReader::with_capacity(BUFFER_LEN, File::open(&part.path)?);
                file.seek(SeekFrom::Start(data.data_offset + skip * block))?;
                copy_bytes(&mut file, out, frames * block, &mut buf, &mut meter)?;
                position += frames;
            }
        }
        if position < total_frames {
            write_fill(
                out,
                format.silence_byte(),
                (total_frames - position) * block,
                &mut buf,
                &mut meter,
            )?;
        }
        out.flush()?;
        Ok(total_frames)
    })
}

/// Copies a finished WAV (the listening mix, or an older recording's only file) as it is.
/// Returns the number of bytes copied.
pub fn copy_wav(
    src_path: &Path,
    out_path: &Path,
    progress: Progress<'_>,
    cancel: &AtomicBool,
) -> Result<u64, AudioExportError> {
    let mut src = File::open(src_path).map_err(|_| AudioExportError::unreadable(src_path))?;
    let total = src.metadata()?.len();
    write_atomically(out_path, |out| {
        let mut buf = vec![0u8; BUFFER_LEN];
        let mut meter = Meter {
            written: 0,
            total,
            progress,
            cancel,
        };
        copy_bytes(&mut src, out, total, &mut buf, &mut meter)?;
        out.flush()?;
        Ok(total)
    })
}

/// What part of a recording's audio is exported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioExport {
    /// Both tracks, as the player plays them (the listening mix).
    Mix,
    /// One track alone, bit-exact.
    Track(super::TrackKind),
    /// The only file of a recording made before tracks existed.
    Whole,
}

impl AudioExport {
    /// Menu label (interface language).
    pub fn label(self) -> &'static str {
        match self {
            AudioExport::Mix => crate::tr!(es: "Mezcla (WAV)", en: "Mix (WAV)"),
            AudioExport::Track(super::TrackKind::Mic) => {
                crate::tr!(es: "Solo micrófono (WAV)", en: "Microphone only (WAV)")
            }
            AudioExport::Track(super::TrackKind::System) => {
                crate::tr!(es: "Solo sistema (WAV)", en: "System only (WAV)")
            }
            AudioExport::Whole => crate::tr!(es: "Audio completo (WAV)", en: "Full audio (WAV)"),
        }
    }

    /// Suffix of the exported file name (interface language).
    pub fn file_suffix(self) -> &'static str {
        match self {
            AudioExport::Mix => crate::tr!(es: "mezcla", en: "mix"),
            AudioExport::Track(super::TrackKind::Mic) => {
                crate::tr!(es: "micrófono", en: "microphone")
            }
            AudioExport::Track(super::TrackKind::System) => {
                crate::tr!(es: "sistema", en: "system")
            }
            AudioExport::Whole => crate::tr!(es: "audio", en: "audio"),
        }
    }
}

/// Audio exports offered for a recording with these tracks: the mix and each track when
/// there are two, the track itself when there is one, the old single file otherwise.
pub fn choices(tracks: &[super::TrackKind]) -> Vec<AudioExport> {
    match tracks.len() {
        0 => vec![AudioExport::Whole],
        1 => vec![AudioExport::Track(tracks[0])],
        _ => std::iter::once(AudioExport::Mix)
            .chain(
                super::TrackKind::ALL
                    .into_iter()
                    .filter(|t| tracks.contains(t))
                    .map(AudioExport::Track),
            )
            .collect(),
    }
}

/// File name stem from a title: characters file systems reject become "-", blanks are
/// trimmed, and the result is kept short. Never empty.
pub fn sanitize_stem(title: &str) -> String {
    const MAX_CHARS: usize = 80;
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .take(MAX_CHARS)
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        crate::tr!(es: "grabación", en: "recording").to_string()
    } else {
        cleaned.to_string()
    }
}

/// `<folder>/<stem> - <suffix>.wav`, or with " (2)", " (3)"… when taken.
pub fn unique_export_path(
    folder: &Path,
    stem: &str,
    suffix: &str,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    let first = folder.join(format!("{stem} - {suffix}.wav"));
    if !exists(&first) {
        return first;
    }
    (2u32..)
        .map(|n| folder.join(format!("{stem} - {suffix} ({n}).wav")))
        .find(|p| !exists(p))
        .unwrap_or(first)
}

/// Inputs of one export (resolved from the database on the UI thread).
#[derive(Debug, Clone)]
pub struct ExportJob {
    pub choice: AudioExport,
    /// Tracks of the recording (empty for older recordings).
    pub tracks: Vec<TrackSource>,
    /// The listening mix, or the only file of an older recording.
    pub mix_path: PathBuf,
    pub out_path: PathBuf,
}

/// Runs an export (meant for a background thread).
pub fn run_export(
    job: &ExportJob,
    progress: Progress<'_>,
    cancel: &AtomicBool,
) -> Result<PathBuf, AudioExportError> {
    match job.choice {
        AudioExport::Track(kind) => {
            let source = job
                .tracks
                .iter()
                .find(|t| t.track == kind)
                .ok_or_else(AudioExportError::nothing)?;
            export_track_lossless(source, &job.out_path, progress, cancel)?;
        }
        AudioExport::Mix | AudioExport::Whole => {
            if job.mix_path.exists() {
                copy_wav(&job.mix_path, &job.out_path, progress, cancel)?;
            } else if job.choice == AudioExport::Mix && !job.tracks.is_empty() {
                // The listening mix is missing: rebuild it straight into the export.
                let tmp = temp_path(&job.out_path);
                progress(0, 1);
                if let Err(e) = write_mix(&job.tracks, &tmp) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e.into());
                }
                std::fs::rename(&tmp, &job.out_path)?;
                progress(1, 1);
            } else {
                return Err(AudioExportError::nothing());
            }
        }
    }
    Ok(job.out_path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::assemble::PartRef;
    use crate::capture::TrackKind;
    use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

    fn spec(rate: u32) -> WavSpec {
        WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        }
    }

    fn write_part(dir: &Path, name: &str, rate: u32, samples: &[i16]) -> PathBuf {
        let path = dir.join(name);
        let mut w = WavWriter::create(&path, spec(rate)).unwrap();
        for s in samples {
            w.write_sample(*s).unwrap();
        }
        w.finalize().unwrap();
        path
    }

    fn part(path: PathBuf, start: u64, length: u64) -> PartRef {
        PartRef {
            path,
            start_sample: start,
            length,
        }
    }

    fn read_samples(path: &Path) -> (WavSpec, Vec<i16>) {
        let mut r = WavReader::open(path).unwrap();
        let spec = r.spec();
        let samples = r.samples::<i16>().map(|s| s.unwrap()).collect();
        (spec, samples)
    }

    fn no_progress() -> impl FnMut(u64, u64) {
        |_, _| {}
    }

    #[test]
    fn parts_are_joined_bit_exact_with_silence_in_the_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let a: Vec<i16> = vec![1, -2, 3, i16::MIN, i16::MAX];
        let b: Vec<i16> = vec![7, 8, 9];
        let source = TrackSource {
            track: TrackKind::Mic,
            parts: vec![
                // Out of order on purpose: the timeline decides.
                part(write_part(dir.path(), "b.wav", 48_000, &b), 8, 3),
                part(write_part(dir.path(), "a.wav", 48_000, &a), 0, 5),
            ],
        };
        let out = dir.path().join("out.wav");
        let frames =
            export_track_lossless(&source, &out, &mut no_progress(), &AtomicBool::new(false))
                .unwrap();
        assert_eq!(frames, 11);
        let (spec_out, samples) = read_samples(&out);
        assert_eq!(spec_out, spec(48_000));
        assert_eq!(
            samples,
            vec![1, -2, 3, i16::MIN, i16::MAX, 0, 0, 0, 7, 8, 9]
        );
        assert!(!temp_path(&out).exists(), "no temporary file is left");
    }

    #[test]
    fn header_sizes_match_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = TrackSource {
            track: TrackKind::System,
            parts: vec![part(
                write_part(dir.path(), "a.wav", 48_000, &[5; 10]),
                3,
                10,
            )],
        };
        let out = dir.path().join("out.wav");
        export_track_lossless(&source, &out, &mut no_progress(), &AtomicBool::new(false)).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        let riff = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let data = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
        assert_eq!(riff, bytes.len() - 8);
        assert_eq!(data, bytes.len() - 44);
        assert_eq!(data, 13 * 2);
        // The PCM bytes after the leading silence are the part's own bytes.
        let part_bytes = std::fs::read(dir.path().join("a.wav")).unwrap();
        assert_eq!(&bytes[44 + 6..], &part_bytes[44..]);
    }

    #[test]
    fn a_file_shorter_than_registered_is_padded_like_the_player_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let source = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part(write_part(dir.path(), "a.wav", 48_000, &[4, 4]), 0, 5)],
        };
        let out = dir.path().join("out.wav");
        export_track_lossless(&source, &out, &mut no_progress(), &AtomicBool::new(false)).unwrap();
        assert_eq!(read_samples(&out).1, vec![4, 4, 0, 0, 0]);
    }

    #[test]
    fn a_part_left_open_by_a_crash_is_read_to_its_last_whole_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_part(dir.path(), "a.wav", 48_000, &[1, 2, 3]);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[40..44].copy_from_slice(&0u32.to_le_bytes()); // stale size
        bytes.push(0xAB); // half a frame
        std::fs::write(&path, bytes).unwrap();
        let source = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part(path, 0, 3)],
        };
        let out = dir.path().join("out.wav");
        export_track_lossless(&source, &out, &mut no_progress(), &AtomicBool::new(false)).unwrap();
        assert_eq!(read_samples(&out).1, vec![1, 2, 3]);
    }

    #[test]
    fn parts_in_different_formats_are_refused_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let source = TrackSource {
            track: TrackKind::Mic,
            parts: vec![
                part(write_part(dir.path(), "a.wav", 48_000, &[1]), 0, 1),
                part(write_part(dir.path(), "b.wav", 44_100, &[1]), 1, 1),
            ],
        };
        let out = dir.path().join("out.wav");
        let err = export_track_lossless(&source, &out, &mut no_progress(), &AtomicBool::new(false))
            .unwrap_err();
        assert!(
            matches!(err, AudioExportError::FormatMismatch { ref path, .. }
            if path.ends_with("b.wav"))
        );
        assert!(!out.exists() && !temp_path(&out).exists());
    }

    #[test]
    fn a_cancelled_export_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let source = TrackSource {
            track: TrackKind::Mic,
            parts: vec![part(write_part(dir.path(), "a.wav", 48_000, &[1; 8]), 0, 8)],
        };
        let out = dir.path().join("out.wav");
        let err = export_track_lossless(&source, &out, &mut no_progress(), &AtomicBool::new(true))
            .unwrap_err();
        assert!(matches!(err, AudioExportError::Cancelled(_)));
        assert!(!out.exists() && !temp_path(&out).exists());
    }

    #[test]
    fn riff_limit_is_checked() {
        assert!(fits_in_riff(1_000, 2));
        // 4 GiB of 16-bit mono: 2^31 frames of 2 bytes do not fit with the header.
        assert!(!fits_in_riff(1 << 31, 2));
        assert!(fits_in_riff((u64::from(u32::MAX) - 36) / 2, 2));
        assert!(!fits_in_riff(u64::MAX, 2));
    }

    #[test]
    fn the_mix_is_copied_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let mix = write_part(dir.path(), "recording.wav", 48_000, &[9, -9, 9]);
        let job = ExportJob {
            choice: AudioExport::Mix,
            tracks: Vec::new(),
            mix_path: mix.clone(),
            out_path: dir.path().join("out.wav"),
        };
        let mut last = (0, 0);
        let path = run_export(
            &job,
            &mut |done, total| last = (done, total),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(&mix).unwrap());
        assert_eq!(last.0, last.1);
    }

    #[test]
    fn a_missing_mix_is_rebuilt_from_the_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let track = |kind, name| TrackSource {
            track: kind,
            parts: vec![part(
                write_part(dir.path(), name, 48_000, &[1000; 480]),
                0,
                480,
            )],
        };
        let job = ExportJob {
            choice: AudioExport::Mix,
            tracks: vec![
                track(TrackKind::Mic, "m.wav"),
                track(TrackKind::System, "s.wav"),
            ],
            mix_path: dir.path().join("missing.wav"),
            out_path: dir.path().join("out.wav"),
        };
        run_export(&job, &mut no_progress(), &AtomicBool::new(false)).unwrap();
        assert_eq!(read_samples(&job.out_path).1.len(), 480);
    }

    #[test]
    fn a_track_export_uses_that_track_only() {
        let dir = tempfile::tempdir().unwrap();
        let job = ExportJob {
            choice: AudioExport::Track(TrackKind::System),
            tracks: vec![
                TrackSource {
                    track: TrackKind::Mic,
                    parts: vec![part(write_part(dir.path(), "m.wav", 48_000, &[1, 1]), 0, 2)],
                },
                TrackSource {
                    track: TrackKind::System,
                    parts: vec![part(write_part(dir.path(), "s.wav", 48_000, &[2, 2]), 0, 2)],
                },
            ],
            mix_path: dir.path().join("recording.wav"),
            out_path: dir.path().join("out.wav"),
        };
        run_export(&job, &mut no_progress(), &AtomicBool::new(false)).unwrap();
        assert_eq!(read_samples(&job.out_path).1, vec![2, 2]);
    }

    #[test]
    fn choices_follow_the_tracks_of_the_recording() {
        assert_eq!(
            choices(&[TrackKind::System, TrackKind::Mic]),
            vec![
                AudioExport::Mix,
                AudioExport::Track(TrackKind::Mic),
                AudioExport::Track(TrackKind::System)
            ]
        );
        assert_eq!(
            choices(&[TrackKind::Mic]),
            vec![AudioExport::Track(TrackKind::Mic)]
        );
        assert_eq!(choices(&[]), vec![AudioExport::Whole]);
    }

    #[test]
    fn file_names_are_safe_and_never_overwrite() {
        assert_eq!(
            sanitize_stem("Reunión: Q1/Q2 \"plan\""),
            "Reunión- Q1-Q2 -plan-"
        );
        assert_eq!(sanitize_stem("  ..  "), sanitize_stem(""));
        assert!(!sanitize_stem("").is_empty());
        assert_eq!(sanitize_stem(&"a".repeat(200)).chars().count(), 80);
        let folder = Path::new("/r");
        let taken = |p: &Path| {
            p == Path::new("/r/Jota - mezcla.wav") || p == Path::new("/r/Jota - mezcla (2).wav")
        };
        assert_eq!(
            unique_export_path(folder, "Jota", "mezcla", taken),
            PathBuf::from("/r/Jota - mezcla (3).wav")
        );
        assert_eq!(
            unique_export_path(folder, "Jota", "sistema", taken),
            PathBuf::from("/r/Jota - sistema.wav")
        );
    }
}
