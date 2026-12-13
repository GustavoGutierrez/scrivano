//! Whisper model files for Ajustes → Transcripción: names people can read, real sizes,
//! and "Probar modelo" (load time and speed on a known piece of audio, reported as plain
//! language with the real-time factor as secondary text). Processing time says nothing
//! about accuracy, and the UI says so.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;
use whisper_rs::WhisperContext;

use crate::database::Database;
use crate::transcription::{TranscriptionLanguage, WhisperBackend};

/// Seconds of audio "Probar modelo" transcribes per track (spec: 30 s).
pub const BENCH_SECONDS: f64 = 30.0;
const RATE: f64 = 16_000.0;

/// One model file found in the models folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFile {
    pub file_name: String,
    pub path: String,
    /// Real size on disk; `None` when the file is missing.
    pub size: Option<u64>,
}

impl ModelFile {
    pub fn from_path(file_name: &str, path: &str) -> Self {
        Self {
            file_name: file_name.to_string(),
            path: path.to_string(),
            size: std::fs::metadata(path).ok().map(|m| m.len()),
        }
    }

    pub fn exists(&self) -> bool {
        self.size.is_some()
    }

    /// "Medium · Q5_0".
    pub fn display_name(&self) -> String {
        let (family, quant) = describe_model_file(&self.file_name);
        match quant {
            Some(q) => format!("{family} · {q}"),
            None => family,
        }
    }
}

/// `ggml-medium-q5_0.bin` → ("Medium", Some("Q5_0")); `ggml-large-v3-turbo.bin` →
/// ("Large v3 turbo", None).
pub fn describe_model_file(file_name: &str) -> (String, Option<String>) {
    let stem = file_name
        .strip_suffix(".bin")
        .unwrap_or(file_name)
        .trim_start_matches("ggml-");
    let mut words: Vec<&str> = stem.split(['-', '_']).collect();
    // Quantization: q5_0 / q8_0 / q4_k (split by '_' above, so glue it back).
    let mut quant = None;
    if let Some(pos) = words.iter().position(|w| {
        w.len() >= 2 && w.starts_with('q') && w[1..].chars().all(|c| c.is_ascii_digit())
    }) {
        let rest: Vec<&str> = words.drain(pos..).collect();
        quant = Some(rest.join("_").to_ascii_uppercase());
    }
    let mut family = words.join(" ");
    if let Some(first) = family.get(..1) {
        family = format!("{}{}", first.to_uppercase(), &family[1..]);
    }
    if family.is_empty() {
        family = file_name.to_string();
    }
    (family, quant)
}

/// Decimal size in the interface language: "539 MB", "1,6 GB" (English "1.6 GB").
pub fn format_size(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{} GB", local_decimal(b / GB, 1))
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else {
        format!("{:.0} kB", (b / 1_000.0).max(1.0))
    }
}

/// `value` with `decimals` decimals in the interface language (Spanish comma).
fn local_decimal(value: f64, decimals: usize) -> String {
    crate::i18n::format_decimal(crate::i18n::lang(), value, decimals)
}

/// Result of "Probar modelo".
#[derive(Debug, Clone, PartialEq)]
pub struct SpeedReport {
    /// Seconds to load the model (`None` when it was already loaded).
    pub load_secs: Option<f64>,
    pub audio_secs: f64,
    pub process_secs: f64,
    pub threads: i32,
    pub backend: WhisperBackend,
    pub tracks: usize,
}

impl SpeedReport {
    /// Real-time factor: seconds processing / seconds of audio.
    pub fn rtf(&self) -> Option<f64> {
        (self.audio_secs > 0.0 && self.process_secs.is_finite())
            .then(|| self.process_secs / self.audio_secs)
    }

    /// Main sentence: "Unas 4,2 veces más rápido que el tiempo real".
    pub fn plain_speed(&self) -> String {
        let Some(rtf) = self.rtf().filter(|r| *r > 0.0) else {
            return crate::tr!(
                es: "No se pudo medir la velocidad.",
                en: "The speed could not be measured."
            )
            .to_string();
        };
        let factor = 1.0 / rtf;
        if (0.9..=1.1).contains(&factor) {
            crate::tr!(
                es: "Más o menos al ritmo del tiempo real",
                en: "About as fast as real time"
            )
            .to_string()
        } else if factor > 1.0 {
            let times = local_decimal(factor, 1);
            crate::trf!(
                es: "Unas {times} veces más rápido que el tiempo real",
                en: "About {times} times faster than real time"
            )
        } else {
            let times = local_decimal(rtf, 1);
            crate::trf!(
                es: "Unas {times} veces más lento que el tiempo real",
                en: "About {times} times slower than real time"
            )
        }
    }

    /// What a one-hour meeting would take, in words.
    pub fn hour_estimate(&self) -> Option<String> {
        let minutes = (self.rtf()? * 60.0).ceil().max(1.0) as u64;
        Some(if minutes >= 120 {
            let hours = minutes / 60;
            crate::trf!(
                es: "Una reunión de 1 hora tardaría unas {hours} horas en pasarse a texto.",
                en: "A 1-hour meeting would take about {hours} hours to transcribe."
            )
        } else {
            crate::trn!(
                minutes,
                es: [
                    "Una reunión de 1 hora tardaría {minutes} minuto en pasarse a texto.",
                    "Una reunión de 1 hora tardaría unos {minutes} minutos en pasarse a texto."
                ],
                en: [
                    "A 1-hour meeting would take {minutes} minute to transcribe.",
                    "A 1-hour meeting would take about {minutes} minutes to transcribe."
                ]
            )
        })
    }

    /// Secondary line with the numbers.
    pub fn details(&self) -> String {
        let rtf = local_decimal(self.rtf().unwrap_or(0.0), 2);
        let mut parts = vec![crate::trf!(
            es: "Factor de tiempo real (RTF): {rtf}",
            en: "Real-time factor (RTF): {rtf}"
        )];
        parts.push(match self.load_secs {
            Some(load) => {
                let load = local_decimal(load, 1);
                crate::trf!(es: "carga {load} s", en: "load {load} s")
            }
            None => crate::tr!(es: "modelo ya cargado", en: "model already loaded").to_string(),
        });
        let audio = self.audio_secs.round();
        let tracks = self.tracks;
        parts.push(crate::trn!(
            tracks,
            es: ["{audio} s de audio en {tracks} pista", "{audio} s de audio en {tracks} pistas"],
            en: ["{audio} s of audio in {tracks} track", "{audio} s of audio in {tracks} tracks"]
        ));
        let threads = self.threads;
        parts.push(crate::trn!(
            threads,
            es: ["{threads} hilo", "{threads} hilos"],
            en: ["{threads} thread", "{threads} threads"]
        ));
        parts.push(self.backend.label().to_string());
        parts.join(" · ")
    }
}

/// The first `secs` seconds of 16 kHz audio.
pub fn first_seconds(samples: &[f32], secs: f64) -> &[f32] {
    let n = ((secs.max(0.0) * RATE) as usize).min(samples.len());
    &samples[..n]
}

/// Known audio for the test: up to 30 s of every track with sound of the newest
/// recording that has audio (the same per-track strategy as production).
///
/// # Errors
/// No recording with readable audio.
pub fn bench_samples(db: &Database) -> anyhow::Result<Vec<Vec<f32>>> {
    let cancel = AtomicBool::new(false);
    for entry in db
        .list_recordings()
        .context(crate::tr!(es: "biblioteca", en: "library"))?
    {
        let tracks = crate::processing::tracks_of_recording(db, entry.id).unwrap_or_default();
        let mut found = Vec::new();
        if tracks.is_empty() {
            let wav = crate::database::recording_files(&entry.filepath)
                .into_iter()
                .find(|p| p.extension().is_some_and(|e| e == "wav") && p.exists());
            if let Some(wav) = wav {
                if let Ok(samples) = crate::notebook::worker::read_wav_mono_16k(&wav) {
                    found.push(first_seconds(&samples, BENCH_SECONDS).to_vec());
                }
            }
        } else {
            for track in &tracks {
                if let Ok(input) = crate::capture::assemble::read_track_16k(track, &cancel) {
                    if input.peak >= crate::processing::SILENT_TRACK_PEAK {
                        found.push(first_seconds(&input.samples, BENCH_SECONDS).to_vec());
                    }
                }
            }
        }
        found.retain(|s| s.len() as f64 >= RATE);
        if !found.is_empty() {
            return Ok(found);
        }
    }
    anyhow::bail!(crate::tr!(
        es: "no hay grabaciones con audio",
        en: "there are no recordings with audio"
    ))
}

/// Loads `model_path` (unless `loaded` is that model already) and transcribes every
/// sample, measuring load and processing separately.
///
/// # Errors
/// The model cannot be loaded or Whisper fails.
pub fn run_benchmark(
    model_path: &Path,
    use_gpu: bool,
    loaded: Option<Arc<WhisperContext>>,
    samples: &[Vec<f32>],
    language: TranscriptionLanguage,
) -> anyhow::Result<SpeedReport> {
    let (ctx, load_secs, backend) = match loaded {
        Some(ctx) => (ctx, None, crate::transcription::active_backend()),
        None => {
            let start = Instant::now();
            let (ctx, backend) =
                crate::transcription::init_whisper(&model_path.to_string_lossy(), use_gpu)?;
            (Arc::new(ctx), Some(start.elapsed().as_secs_f64()), backend)
        }
    };
    let start = Instant::now();
    for audio in samples {
        crate::transcription::transcribe_with_segments(&ctx, audio, language, |_| {})?;
    }
    let available = std::thread::available_parallelism().map_or(1, |n| n.get());
    Ok(SpeedReport {
        load_secs,
        audio_secs: samples.iter().map(|s| s.len() as f64 / RATE).sum(),
        process_secs: start.elapsed().as_secs_f64(),
        threads: crate::transcription::whisper_thread_count(available),
        backend,
        tracks: samples.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(audio: f64, process: f64) -> SpeedReport {
        SpeedReport {
            load_secs: Some(1.84),
            audio_secs: audio,
            process_secs: process,
            threads: 8,
            backend: WhisperBackend::Cpu,
            tracks: 2,
        }
    }

    #[test]
    fn model_names_are_readable() {
        assert_eq!(
            describe_model_file("ggml-medium-q5_0.bin"),
            ("Medium".to_string(), Some("Q5_0".to_string()))
        );
        assert_eq!(
            describe_model_file("ggml-large-v3-turbo-q8_0.bin"),
            ("Large v3 turbo".to_string(), Some("Q8_0".to_string()))
        );
        assert_eq!(
            describe_model_file("ggml-small.bin"),
            ("Small".to_string(), None)
        );
        assert_eq!(
            ModelFile {
                file_name: "ggml-medium-q5_0.bin".into(),
                path: "/m".into(),
                size: None
            }
            .display_name(),
            "Medium · Q5_0"
        );
    }

    #[test]
    fn sizes_use_decimal_units_and_spanish_commas() {
        assert_eq!(format_size(539_212_467), "539 MB");
        assert_eq!(format_size(1_620_000_000), "1,6 GB");
        assert_eq!(format_size(12), "1 kB");
    }

    #[test]
    fn english_uses_points_and_english_words() {
        use crate::i18n::{with_lang, Lang};
        with_lang(Lang::En, || {
            assert_eq!(format_size(1_620_000_000), "1.6 GB");
            let fast = report(60.0, 14.3);
            assert_eq!(fast.plain_speed(), "About 4.2 times faster than real time");
            assert!(fast.details().contains("60 s of audio in 2 tracks"));
            assert!(fast.details().ends_with("8 threads · CPU"));
            assert_eq!(
                fast.hour_estimate().as_deref(),
                Some("A 1-hour meeting would take about 15 minutes to transcribe.")
            );
        });
    }

    #[test]
    fn missing_files_have_no_size() {
        let missing = ModelFile::from_path("ggml-x.bin", "/nonexistent/ggml-x.bin");
        assert!(!missing.exists());
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("ggml-tiny.bin");
        std::fs::write(&path, vec![0u8; 2_048]).expect("write");
        let found = ModelFile::from_path("ggml-tiny.bin", &path.to_string_lossy());
        assert_eq!(found.size, Some(2_048));
    }

    #[test]
    fn speed_is_said_in_plain_words_with_the_rtf_as_detail() {
        let fast = report(60.0, 14.3);
        assert_eq!(
            fast.plain_speed(),
            "Unas 4,2 veces más rápido que el tiempo real"
        );
        assert!(fast
            .details()
            .starts_with("Factor de tiempo real (RTF): 0,24"));
        assert!(fast.details().contains("carga 1,8 s"));
        assert!(fast.details().contains("60 s de audio en 2 pistas"));
        assert!(fast.details().ends_with("8 hilos · CPU"));
        assert_eq!(
            fast.hour_estimate().as_deref(),
            Some("Una reunión de 1 hora tardaría unos 15 minutos en pasarse a texto.")
        );

        let slow = report(30.0, 75.0);
        assert_eq!(
            slow.plain_speed(),
            "Unas 2,5 veces más lento que el tiempo real"
        );
        assert_eq!(
            slow.hour_estimate().as_deref(),
            Some("Una reunión de 1 hora tardaría unas 2 horas en pasarse a texto.")
        );
        assert_eq!(
            report(30.0, 31.0).plain_speed(),
            "Más o menos al ritmo del tiempo real"
        );
        assert_eq!(
            report(0.0, 1.0).plain_speed(),
            "No se pudo medir la velocidad."
        );
        let loaded = SpeedReport {
            load_secs: None,
            ..report(30.0, 10.0)
        };
        assert!(loaded.details().contains("modelo ya cargado"));
    }

    #[test]
    fn the_sample_is_at_most_thirty_seconds() {
        let samples = vec![0.0f32; 16_000 * 45];
        assert_eq!(first_seconds(&samples, BENCH_SECONDS).len(), 16_000 * 30);
        assert_eq!(first_seconds(&samples[..100], BENCH_SECONDS).len(), 100);
    }

    #[test]
    fn without_recordings_there_is_no_sample() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("db");
        assert!(bench_samples(&db).is_err());
    }

    #[test]
    fn legacy_recordings_provide_their_wav_as_sample() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("db");
        let txt = dir.path().join("grabacion.txt");
        let wav = dir.path().join("grabacion.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&wav, spec).expect("create");
        for i in 0..(16_000 * 40) {
            w.write_sample(((i % 100) as i16 - 50) * 100)
                .expect("sample");
        }
        w.finalize().expect("finalize");
        db.insert_recording(crate::database::NewRecording {
            filename: "grabacion.txt",
            filepath: &txt.to_string_lossy(),
            created_at: "2026-10-20 10:00:00",
            duration_secs: 40.0,
            ollama_used: false,
            ollama_model: None,
            title: None,
            tags: None,
        })
        .expect("recording");
        let samples = bench_samples(&db).expect("sample");
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].len(), 16_000 * 30);
    }

    /// Manual: `SCRIVANO_BENCH_MODEL=models/ggml-medium-q5_0.bin cargo test --release
    /// probar_modelo -- --ignored --nocapture`
    #[test]
    #[ignore = "manual: requires a GGML model"]
    fn probar_modelo_on_synthetic_audio() {
        let model = std::env::var("SCRIVANO_BENCH_MODEL")
            .unwrap_or_else(|_| "models/ggml-medium-q5_0.bin".to_string());
        let audio = vec![0.0f32; 16_000 * 5];
        let report = run_benchmark(
            Path::new(&model),
            false,
            None,
            &[audio],
            TranscriptionLanguage::Spanish,
        )
        .expect("bench");
        println!("{} | {}", report.plain_speed(), report.details());
    }
}
