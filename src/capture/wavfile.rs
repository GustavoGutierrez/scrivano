//! Minimal RIFF/WAVE inspection to recover parts left open by a crash.
//!
//! A part that was still being written has a header whose sizes are stale (0, or the
//! value of the last periodic flush). It is repairable only when its format chunk is
//! readable and matches the session format, because then the data length is simply
//! "everything after the `data` chunk header, rounded down to whole samples".

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use hound::{SampleFormat, WavSpec, WavWriter};

/// Format and data location read from a WAV header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavLayout {
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    /// Byte offset of the first sample.
    pub data_offset: u64,
    /// Data length the header claims.
    pub declared_data_len: u32,
}

impl WavLayout {
    pub fn block_align(&self) -> u64 {
        u64::from(self.channels) * u64::from(self.bits_per_sample / 8)
    }
}

/// Parses the chunks of a WAV header (`bytes` = the beginning of the file).
pub fn parse_layout(bytes: &[u8]) -> Option<WavLayout> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?);
        let body = offset + 8;
        if id == b"fmt " {
            if body + 16 > bytes.len() {
                return None;
            }
            let b = &bytes[body..body + 16];
            fmt = Some((
                u16::from_le_bytes([b[0], b[1]]),
                u16::from_le_bytes([b[2], b[3]]),
                u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
                u16::from_le_bytes([b[14], b[15]]),
            ));
        } else if id == b"data" {
            let (format_tag, channels, sample_rate, bits_per_sample) = fmt?;
            return Some(WavLayout {
                format_tag,
                channels,
                sample_rate,
                bits_per_sample,
                data_offset: body as u64,
                declared_data_len: size,
            });
        }
        // Chunks are padded to an even size.
        offset = body.checked_add(size as usize + (size as usize & 1))?;
    }
    None
}

/// What a part file on disk turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartHealth {
    /// Header and file length agree.
    Complete { samples: u64 },
    /// Format known, header sizes stale: `samples` whole samples can be copied.
    Repairable { samples: u64 },
    /// Header unreadable or another format: left untouched.
    Unknown,
}

/// Session format every part must have (mono PCM16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpectedFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
}

impl ExpectedFormat {
    pub fn spec(&self) -> WavSpec {
        WavSpec {
            channels: self.channels,
            sample_rate: self.sample_rate,
            bits_per_sample: self.bits_per_sample,
            sample_format: SampleFormat::Int,
        }
    }

    fn matches(&self, layout: &WavLayout) -> bool {
        // 1 = PCM, 0xFFFE = extensible (hound uses it for some layouts).
        (layout.format_tag == 1 || layout.format_tag == 0xFFFE)
            && layout.channels == self.channels
            && layout.sample_rate == self.sample_rate
            && layout.bits_per_sample == self.bits_per_sample
    }
}

fn read_head(path: &Path) -> io::Result<(Vec<u8>, u64)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut head = vec![0u8; 4096.min(len as usize)];
    file.read_exact(&mut head)?;
    Ok((head, len))
}

/// Classifies the part at `path` against the session format.
pub fn inspect(path: &Path, expected: ExpectedFormat) -> io::Result<PartHealth> {
    let (head, file_len) = read_head(path)?;
    let Some(layout) = parse_layout(&head) else {
        return Ok(PartHealth::Unknown);
    };
    if !expected.matches(&layout) || layout.block_align() == 0 {
        return Ok(PartHealth::Unknown);
    }
    let on_disk = file_len.saturating_sub(layout.data_offset);
    let samples = on_disk / layout.block_align();
    if u64::from(layout.declared_data_len) == on_disk {
        Ok(PartHealth::Complete { samples })
    } else {
        Ok(PartHealth::Repairable { samples })
    }
}

/// Copies the readable samples of `src` into a new, valid WAV at `dst`. `src` is only
/// read, never modified or deleted. Returns the number of samples copied.
pub fn repair_copy(src: &Path, dst: &Path, expected: ExpectedFormat) -> io::Result<u64> {
    let (head, file_len) = read_head(src)?;
    let layout = parse_layout(&head)
        .filter(|l| expected.matches(l))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unknown part format"))?;
    let samples = file_len.saturating_sub(layout.data_offset) / layout.block_align().max(1);
    let mut file = File::open(src)?;
    file.seek(SeekFrom::Start(layout.data_offset))?;
    let mut reader = io::BufReader::new(file.take(samples * layout.block_align()));
    let mut writer = WavWriter::create(dst, expected.spec()).map_err(io::Error::other)?;
    let mut buf = [0u8; 2];
    let mut copied = 0u64;
    while copied < samples {
        reader.read_exact(&mut buf)?;
        writer
            .write_sample(i16::from_le_bytes(buf))
            .map_err(io::Error::other)?;
        copied += 1;
    }
    writer.finalize().map_err(io::Error::other)?;
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: ExpectedFormat = ExpectedFormat {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 16,
    };

    fn write_wav(path: &Path, samples: &[i16]) {
        let mut w = WavWriter::create(path, FORMAT.spec()).expect("create");
        for s in samples {
            w.write_sample(*s).expect("write");
        }
        w.finalize().expect("finalize");
    }

    #[test]
    fn finalized_files_are_complete() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.wav");
        write_wav(&path, &[1, 2, 3, 4]);
        assert_eq!(
            inspect(&path, FORMAT).expect("inspect"),
            PartHealth::Complete { samples: 4 }
        );
    }

    #[test]
    fn stale_headers_are_repairable_into_a_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mic_0001.part");
        write_wav(&path, &[]);
        // Simulate a crash: samples appended after the last header update.
        let mut bytes = std::fs::read(&path).expect("read");
        for s in [100i16, -200, 300] {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        bytes.push(7); // half a sample at the end
        std::fs::write(&path, &bytes).expect("write");
        let before = std::fs::read(&path).expect("read");

        assert_eq!(
            inspect(&path, FORMAT).expect("inspect"),
            PartHealth::Repairable { samples: 3 }
        );
        let copy = dir.path().join("mic_0001.recovered.wav");
        assert_eq!(repair_copy(&path, &copy, FORMAT).expect("repair"), 3);
        let reader = hound::WavReader::open(&copy).expect("valid wav");
        let samples: Vec<i16> = reader.into_samples().map(|s| s.expect("sample")).collect();
        assert_eq!(samples, vec![100, -200, 300]);
        assert_eq!(
            std::fs::read(&path).expect("read"),
            before,
            "original untouched"
        );
    }

    #[test]
    fn garbage_or_other_formats_are_unknown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let junk = dir.path().join("junk.part");
        std::fs::write(&junk, b"not a wav at all").expect("write");
        assert_eq!(
            inspect(&junk, FORMAT).expect("inspect"),
            PartHealth::Unknown
        );
        assert!(repair_copy(&junk, &dir.path().join("x.wav"), FORMAT).is_err());

        let stereo = dir.path().join("stereo.wav");
        let spec = WavSpec {
            channels: 2,
            ..FORMAT.spec()
        };
        let mut w = WavWriter::create(&stereo, spec).expect("create");
        w.write_sample(1i16).expect("w");
        w.write_sample(1i16).expect("w");
        w.finalize().expect("fin");
        assert_eq!(
            inspect(&stereo, FORMAT).expect("inspect"),
            PartHealth::Unknown
        );
    }

    #[test]
    fn parse_layout_skips_unknown_chunks() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF\0\0\0\0WAVE");
        bytes.extend_from_slice(b"LIST\x03\0\0\0abc\0"); // odd size, padded
        bytes.extend_from_slice(b"fmt \x10\0\0\0");
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&48_000u32.to_le_bytes());
        bytes.extend_from_slice(&96_000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data\x04\0\0\0");
        let layout = parse_layout(&bytes).expect("layout");
        assert_eq!(layout.data_offset as usize, bytes.len());
        assert_eq!(layout.declared_data_len, 4);
        assert_eq!(layout.sample_rate, 48_000);
        assert!(parse_layout(b"RIFF").is_none());
    }
}
