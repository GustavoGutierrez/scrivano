//! Voice gate for the speech regions: the Silero VAD bundled with Scrivano tells which
//! energy regions (see [`crate::speech_regions`]) hold a human voice.
//!
//! The model (`assets/models/ggml-silero-v5.1.2.bin`, MIT, Silero Team) is embedded in
//! the binary. whisper.cpp only loads models from a file, so on first use it is written
//! to the `vad/` subfolder of the app's models folder (only when missing or different)
//! and loaded from there.
//! Anything that fails here is logged and the caller transcribes ungated, as before:
//! transcription never fails because of the voice gate.

use std::ops::Range;
use std::path::{Path, PathBuf};

/// The bundled Silero VAD model (ggml format).
pub const MODEL_BYTES: &[u8] = include_bytes!("../assets/models/ggml-silero-v5.1.2.bin");

/// SHA-256 of [`MODEL_BYTES`] (hex).
pub const MODEL_SHA256: &str = "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf";

/// File name of the model in the models folder.
pub const MODEL_FILE_NAME: &str = "ggml-silero-v5.1.2.bin";

/// Sample rate the VAD expects.
pub const VAD_RATE: u32 = 16_000;

/// A region is kept when at least this much detected voice overlaps it.
pub const MIN_VOICE_OVERLAP_SECONDS: f32 = 0.1;

/// Sample index of a VAD timestamp (centiseconds) at `rate` Hz.
pub fn centiseconds_to_samples(cs: f32, rate: u32) -> usize {
    (f64::from(cs.max(0.0)) * f64::from(rate) / 100.0).round() as usize
}

/// Sample ranges of VAD segments given as `(start, end)` centiseconds, clamped to a
/// track of `len` samples; empty or inverted segments are skipped.
pub fn voice_spans(
    segments: impl IntoIterator<Item = (f32, f32)>,
    rate: u32,
    len: usize,
) -> Vec<Range<usize>> {
    segments
        .into_iter()
        .map(|(start, end)| {
            centiseconds_to_samples(start, rate).min(len)
                ..centiseconds_to_samples(end, rate).min(len)
        })
        .filter(|span| !span.is_empty())
        .collect()
}

/// The `regions` (in order, without overlap) that at least `min_overlap_samples` of
/// `voice` overlap, unchanged: regions are never cut to the voice boundaries.
pub fn keep_voiced_regions(
    regions: &[Range<usize>],
    voice: &[Range<usize>],
    min_overlap_samples: usize,
) -> Vec<Range<usize>> {
    regions
        .iter()
        .filter(|region| {
            let voiced: usize = voice
                .iter()
                .map(|v| {
                    v.end
                        .min(region.end)
                        .saturating_sub(v.start.max(region.start))
                })
                .sum();
            !region.is_empty() && voiced >= min_overlap_samples
        })
        .cloned()
        .collect()
}

/// Hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Subfolder of the models folder holding the VAD model, so it is never listed among the
/// whisper.cpp files people added themselves (`ggml-*.bin` at the top of the folder).
pub const MODEL_SUBDIR: &str = "vad";

/// Writes the bundled model into `dir` unless an identical copy is already there. It is
/// written to a temporary file and renamed, so a crash never leaves half a model.
/// Returns the model's path.
///
/// # Errors
/// The folder cannot be created or the file cannot be written.
pub fn ensure_model(dir: &Path) -> std::io::Result<PathBuf> {
    let path = dir.join(MODEL_FILE_NAME);
    if std::fs::read(&path).is_ok_and(|bytes| sha256_hex(&bytes) == MODEL_SHA256) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir)?;
    // Named after this process so two instances never write the same temporary file.
    let tmp = dir.join(format!("{MODEL_FILE_NAME}.{}.tmp", std::process::id()));
    let written = std::fs::write(&tmp, MODEL_BYTES).and_then(|()| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map(|()| path)
}

/// Voice spans (sample ranges) that the VAD model at `model` finds in a 16 kHz track.
///
/// # Errors
/// The model cannot be loaded or the detection fails.
pub fn detect_voice_with_model(model: &Path, samples: &[f32]) -> anyhow::Result<Vec<Range<usize>>> {
    use anyhow::Context;
    use whisper_rs::{WhisperVadContext, WhisperVadContextParams, WhisperVadParams};

    if samples.is_empty() {
        return Ok(Vec::new());
    }
    let model = model.to_str().context("VAD model path is not UTF-8")?;
    let mut ctx_params = WhisperVadContextParams::new();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
    ctx_params.set_n_threads(i32::try_from(threads).unwrap_or(2));
    ctx_params.set_use_gpu(false);
    // A small model (under 1 MB): loading it per track is cheap, and the context is not
    // `Send`, so it is not cached across the worker's jobs.
    let mut ctx = WhisperVadContext::new(model, ctx_params).context("load the VAD model")?;
    let segments = ctx
        .segments_from_samples(WhisperVadParams::new(), samples)
        .context("run the VAD")?;
    Ok(voice_spans(
        segments.map(|s| (s.start, s.end)),
        VAD_RATE,
        samples.len(),
    ))
}

/// Voice spans of a 16 kHz track, or `None` (logged) when the VAD is unavailable: the
/// caller then keeps every energy region, as before the gate existed.
pub fn detect_voice(samples: &[f32]) -> Option<Vec<Range<usize>>> {
    let store = crate::models::store::ModelStore::from_env();
    let dir = store.dir().join(MODEL_SUBDIR);
    let result = ensure_model(&dir)
        .map_err(anyhow::Error::from)
        .and_then(|model| detect_voice_with_model(&model, samples));
    match result {
        Ok(spans) => Some(spans),
        Err(e) => {
            // i18n-ignore (only logged)
            eprintln!("[vad] voice gate unavailable, transcribing ungated: {e:#}");
            None
        }
    }
}

#[cfg(test)]
// One-element range lists are voice spans and regions here, not mistaken ranges.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    #[test]
    fn centiseconds_become_samples() {
        assert_eq!(centiseconds_to_samples(0.0, RATE), 0);
        assert_eq!(centiseconds_to_samples(100.0, RATE), 16_000);
        assert_eq!(centiseconds_to_samples(1.0, RATE), 160);
        assert_eq!(centiseconds_to_samples(12.5, RATE), 2_000);
        assert_eq!(centiseconds_to_samples(-3.0, RATE), 0);
    }

    #[test]
    fn voice_spans_are_clamped_and_skip_empty_segments() {
        // Empty, inverted and past-the-end segments are skipped.
        let segments = [(10.0, 50.0), (60.0, 60.0), (90.0, 80.0), (200.0, 900.0)];
        assert_eq!(voice_spans(segments, RATE, 32_000), vec![1_600..8_000]);
        assert_eq!(
            voice_spans([(100.0, 300.0)], RATE, 32_000),
            vec![16_000..32_000]
        );
        assert!(voice_spans([], RATE, 32_000).is_empty());
    }

    #[test]
    fn no_voice_drops_every_region() {
        assert!(keep_voiced_regions(&[0..100, 200..300], &[], 10).is_empty());
    }

    #[test]
    fn voice_inside_a_region_keeps_it_whole() {
        assert_eq!(
            keep_voiced_regions(&[0..100, 200..300], &[220..260], 10),
            vec![200..300]
        );
    }

    #[test]
    fn overlap_below_the_threshold_drops_the_region() {
        // 9 samples of voice inside the region, the rest outside it.
        assert!(keep_voiced_regions(&[200..300], &[291..400], 10).is_empty());
        assert_eq!(
            keep_voiced_regions(&[200..300], &[290..400], 10),
            vec![200..300]
        );
    }

    #[test]
    fn overlap_adds_up_across_voice_spans() {
        assert_eq!(
            keep_voiced_regions(&[0..100], &[10..16, 50..55], 10),
            vec![0..100]
        );
        assert!(keep_voiced_regions(&[0..100], &[10..14, 50..55], 10).is_empty());
    }

    #[test]
    fn voice_spanning_several_regions_keeps_each_one_it_covers_enough() {
        let regions = [0..100, 150..250, 300..400];
        assert_eq!(
            keep_voiced_regions(&regions, &[50..305], 10),
            vec![0..100, 150..250]
        );
        assert_eq!(
            keep_voiced_regions(&regions, &[50..310], 10),
            vec![0..100, 150..250, 300..400]
        );
    }

    #[test]
    fn touching_edges_do_not_count_as_overlap() {
        assert!(keep_voiced_regions(&[100..200], &[0..100, 200..300], 1).is_empty());
    }

    #[test]
    fn empty_inputs_give_no_regions() {
        assert!(keep_voiced_regions(&[], &[0..100], 1).is_empty());
        assert!(keep_voiced_regions(&[], &[], 1).is_empty());
    }

    /// Needs the bundled model at runtime: `cargo test -- --ignored vad_model`.
    #[test]
    #[ignore = "loads the Silero VAD model"]
    fn vad_model_hears_no_voice_in_silence_and_a_chime() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let model = ensure_model(tmp.path()).expect("model written");
        let mut samples = vec![0.0f32; 2 * RATE as usize];
        samples
            .extend((0..RATE as usize).map(|i| {
                0.3 * (2.0 * std::f32::consts::PI * 880.0 * i as f32 / RATE as f32).sin()
            }));
        let spans = detect_voice_with_model(&model, &samples).expect("VAD runs");
        assert!(spans.is_empty(), "voice found in a chime: {spans:?}");
    }

    #[test]
    fn the_bundled_model_matches_its_checksum() {
        assert_eq!(sha256_hex(MODEL_BYTES), MODEL_SHA256);
    }

    #[test]
    fn the_model_is_written_once_and_repaired_when_different() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("models");
        let path = ensure_model(&dir).expect("written");
        assert_eq!(path, dir.join(MODEL_FILE_NAME));
        assert_eq!(std::fs::read(&path).expect("read"), MODEL_BYTES);
        std::fs::write(&path, b"broken").expect("corrupt");
        ensure_model(&dir).expect("repaired");
        assert_eq!(std::fs::read(&path).expect("read"), MODEL_BYTES);
        let leftovers: Vec<_> = std::fs::read_dir(&dir).expect("list").collect();
        assert_eq!(leftovers.len(), 1, "no temporary file is left behind");
    }
}
