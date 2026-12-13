//! Waveform peaks for the player: min/max per block, read once per recording from the
//! WAV file (in a background thread) and re-aggregated to the pixel width on screen.

use std::path::Path;

use anyhow::{Context, Result};

/// Minimum and maximum sample value (−1.0..=1.0) of one block.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Peak {
    pub min: f32,
    pub max: f32,
}

/// Peaks of a whole file at a fixed resolution, plus its exact duration.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WavPeaks {
    pub peaks: Vec<Peak>,
    pub duration_secs: f64,
}

/// Number of peaks kept per file; the UI re-aggregates them to its width.
pub const PEAK_RESOLUTION: usize = 4096;

/// Aggregates `samples` into at most `columns` min/max peaks of (almost) equal size.
/// Returns fewer peaks when there are fewer samples than columns.
pub fn aggregate_samples(samples: &[f32], columns: usize) -> Vec<Peak> {
    let columns = columns.min(samples.len());
    (0..columns)
        .map(|i| {
            let start = i * samples.len() / columns;
            let end = (i + 1) * samples.len() / columns;
            samples[start..end]
                .iter()
                .fold(None, |acc: Option<Peak>, &v| {
                    Some(match acc {
                        Some(p) => Peak {
                            min: p.min.min(v),
                            max: p.max.max(v),
                        },
                        None => Peak { min: v, max: v },
                    })
                })
                .unwrap_or_default()
        })
        .collect()
}

/// Re-aggregates already computed peaks to at most `columns` peaks.
pub fn aggregate_peaks(peaks: &[Peak], columns: usize) -> Vec<Peak> {
    let columns = columns.min(peaks.len());
    (0..columns)
        .map(|i| {
            let start = i * peaks.len() / columns;
            let end = (i + 1) * peaks.len() / columns;
            merge(&peaks[start..end])
        })
        .collect()
}

/// Playback position for a click at `fraction` (0.0 = left edge, 1.0 = right edge).
pub fn seek_position(duration_secs: f64, fraction: f32) -> f64 {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return 0.0;
    }
    duration_secs * f64::from(fraction.clamp(0.0, 1.0))
}

/// Fraction of the waveform already played (0.0..=1.0). Unknown durations give 0.
pub fn played_fraction(position_secs: f64, duration_secs: f64) -> f32 {
    if !duration_secs.is_finite() || duration_secs <= 0.0 || !position_secs.is_finite() {
        return 0.0;
    }
    (position_secs / duration_secs).clamp(0.0, 1.0) as f32
}

/// Reads a WAV file and returns [`PEAK_RESOLUTION`] peaks and its duration. Streams the
/// samples, so long recordings never load fully into memory.
pub fn read_wav_peaks(path: &Path) -> Result<WavPeaks> {
    let mut reader = hound::WavReader::open(path).with_context(|| {
        let path = path.display();
        crate::trf!(es: "No se pudo abrir {path}", en: "Could not open {path}")
    })?;
    let spec = reader.spec();
    let frames = reader.duration() as usize;
    let duration_secs = if spec.sample_rate > 0 {
        frames as f64 / f64::from(spec.sample_rate)
    } else {
        0.0
    };
    let mut acc = PeakAccumulator::new(frames * usize::from(spec.channels.max(1)));
    match spec.sample_format {
        hound::SampleFormat::Float => {
            for sample in reader.samples::<f32>() {
                acc.push(sample.with_context(
                    || crate::tr!(es: "Archivo de audio dañado", en: "Damaged audio file"),
                )?);
            }
        }
        hound::SampleFormat::Int => {
            let scale = 2f32.powi(i32::from(spec.bits_per_sample.saturating_sub(1)));
            for sample in reader.samples::<i32>() {
                acc.push(
                    sample.with_context(
                        || crate::tr!(es: "Archivo de audio dañado", en: "Damaged audio file"),
                    )? as f32
                        / scale,
                );
            }
        }
    }
    Ok(WavPeaks {
        peaks: acc.finish(),
        duration_secs,
    })
}

/// Streams samples into [`PEAK_RESOLUTION`] columns (the same split as
/// [`aggregate_samples`]) without keeping the samples.
struct PeakAccumulator {
    total: usize,
    columns: usize,
    peaks: Vec<Peak>,
    current: Option<Peak>,
    index: usize,
    boundary: usize,
}

impl PeakAccumulator {
    fn new(total: usize) -> Self {
        let columns = PEAK_RESOLUTION.min(total);
        Self {
            total,
            columns,
            peaks: Vec::with_capacity(columns),
            current: None,
            index: 0,
            boundary: if columns > 0 { total / columns } else { 0 },
        }
    }

    fn push(&mut self, value: f32) {
        if self.columns == 0 {
            return;
        }
        while self.index >= self.boundary && self.peaks.len() + 1 < self.columns {
            self.peaks.push(self.current.take().unwrap_or_default());
            self.boundary = (self.peaks.len() + 1) * self.total / self.columns;
        }
        self.current = Some(match self.current {
            Some(p) => Peak {
                min: p.min.min(value),
                max: p.max.max(value),
            },
            None => Peak {
                min: value,
                max: value,
            },
        });
        self.index += 1;
    }

    fn finish(mut self) -> Vec<Peak> {
        if self.columns > 0 {
            self.peaks.push(self.current.take().unwrap_or_default());
        }
        // A truncated file yields fewer samples than announced: pad the tail.
        self.peaks.resize(self.columns, Peak::default());
        self.peaks
    }
}

fn merge(peaks: &[Peak]) -> Peak {
    peaks
        .iter()
        .copied()
        .reduce(|a, b| Peak {
            min: a.min.min(b.min),
            max: a.max.max(b.max),
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(min: f32, max: f32) -> Peak {
        Peak { min, max }
    }

    #[test]
    fn aggregates_samples_into_equal_columns() {
        let samples = [0.1, -0.5, 0.9, 0.2, -0.1, -0.3];
        assert_eq!(
            aggregate_samples(&samples, 3),
            vec![peak(-0.5, 0.1), peak(0.2, 0.9), peak(-0.3, -0.1)]
        );
    }

    #[test]
    fn aggregation_covers_every_sample_with_uneven_sizes() {
        let samples: Vec<f32> = (0..10).map(|i| i as f32 / 10.0).collect();
        let peaks = aggregate_samples(&samples, 3);
        assert_eq!(peaks.len(), 3);
        assert_eq!(peaks[0].min, 0.0);
        assert_eq!(peaks[2].max, 0.9);
    }

    #[test]
    fn aggregation_never_returns_more_columns_than_samples() {
        assert_eq!(aggregate_samples(&[0.5, -0.5], 10).len(), 2);
        assert!(aggregate_samples(&[], 10).is_empty());
        assert!(aggregate_samples(&[0.5], 0).is_empty());
    }

    #[test]
    fn peaks_reaggregate_to_the_requested_width() {
        let peaks = vec![
            peak(-0.1, 0.1),
            peak(-0.8, 0.2),
            peak(-0.2, 0.7),
            peak(0.0, 0.3),
        ];
        assert_eq!(
            aggregate_peaks(&peaks, 2),
            vec![peak(-0.8, 0.2), peak(-0.2, 0.7)]
        );
        assert_eq!(aggregate_peaks(&peaks, 8), peaks);
        let wide: Vec<Peak> = (0..4096).map(|_| peak(-0.5, 0.5)).collect();
        assert_eq!(aggregate_peaks(&wide, 300).len(), 300);
    }

    #[test]
    fn seek_position_is_duration_times_normalised_x() {
        assert_eq!(seek_position(120.0, 0.0), 0.0);
        assert_eq!(seek_position(120.0, 0.25), 30.0);
        assert_eq!(seek_position(120.0, 1.0), 120.0);
        assert_eq!(seek_position(120.0, 1.7), 120.0);
        assert_eq!(seek_position(120.0, -0.3), 0.0);
        assert_eq!(seek_position(0.0, 0.5), 0.0);
    }

    #[test]
    fn played_fraction_is_clamped() {
        assert_eq!(played_fraction(30.0, 120.0), 0.25);
        assert_eq!(played_fraction(500.0, 120.0), 1.0);
        assert_eq!(played_fraction(-1.0, 120.0), 0.0);
        assert_eq!(played_fraction(10.0, 0.0), 0.0);
    }

    #[test]
    fn reads_peaks_and_duration_from_a_wav_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("tone.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).expect("writer");
        for i in 0..32_000 {
            let value = if i < 16_000 {
                i16::MAX / 2
            } else {
                -(i16::MAX / 4)
            };
            writer.write_sample(value).expect("sample");
        }
        writer.finalize().expect("finalize");

        let peaks = read_wav_peaks(&path).expect("peaks");
        assert!((peaks.duration_secs - 2.0).abs() < 1e-9);
        assert_eq!(peaks.peaks.len(), PEAK_RESOLUTION);
        assert!((peaks.peaks[0].max - 0.5).abs() < 0.01);
        let last = peaks.peaks[PEAK_RESOLUTION - 1];
        assert!((last.min + 0.25).abs() < 0.01);
    }

    #[test]
    fn missing_or_invalid_files_are_errors() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(read_wav_peaks(&dir.path().join("nope.wav")).is_err());
        let junk = dir.path().join("junk.wav");
        std::fs::write(&junk, b"not a wav").expect("write");
        assert!(read_wav_peaks(&junk).is_err());
    }
}
