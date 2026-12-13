//! Speech recognition behind one boundary, [`SpeechRecognizer`], so other engines
//! (Parakeet over ONNX, …) can be added next to whisper.cpp.
//!
//! [`WhisperRecognizer`] loads its model only when there is something to transcribe and
//! drops it again after a quiet minute, which frees the graphics card memory (and the
//! RAM) between meetings; loading again takes a second or two, little next to a
//! transcription. On a machine with a usable GPU it measures, once per model and
//! graphics driver, whether the GPU or the CPU is faster on a short synthetic sample,
//! and keeps using the faster one. A GPU that fails to load still falls back to the CPU.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use whisper_rs::WhisperContext;

use crate::models::catalog::Engine;
use crate::transcription::{
    gpu_device_present, transcribe_with_prompt, TranscriptSegment, TranscriptionLanguage,
    WhisperBackend, COMPILED_GPU,
};

/// How long a loaded model stays in memory without work.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(60);

/// What a recognizer can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub engine: Engine,
    /// Where it runs now (`None` while nothing is loaded).
    pub backend: Option<WhisperBackend>,
    /// Gives segments with start and end times.
    pub timestamps: bool,
    /// Accepts an initial prompt (the glossary).
    pub prompt: bool,
}

/// Where the model is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    /// Not in memory (never loaded, or released while idle).
    Unloaded,
    Loaded(WhisperBackend),
    /// The last load failed.
    Failed(String),
}

/// One transcription request.
pub struct SpeechJob<'a> {
    /// 16 kHz mono samples.
    pub audio: &'a [f32],
    pub language: TranscriptionLanguage,
    pub prompt: Option<&'a str>,
    /// 0–100.
    pub progress: Box<dyn Fn(i32) + Send + 'static>,
    pub cancel: Option<Arc<AtomicBool>>,
}

/// A speech-to-text engine.
pub trait SpeechRecognizer: Send + Sync {
    fn capabilities(&self) -> Capabilities;

    /// Loads the model now (transcribing loads it too).
    ///
    /// # Errors
    /// The model file is missing or cannot be used.
    fn load(&self) -> Result<()>;

    /// Turns `job.audio` into timed segments.
    ///
    /// # Errors
    /// The model cannot be loaded, the engine fails, or the job was cancelled.
    fn transcribe(&self, job: SpeechJob<'_>) -> Result<Vec<TranscriptSegment>>;

    /// Frees the model's memory now.
    fn unload(&self);

    /// Frees the model when it has not been used for `idle`. Returns whether it did.
    fn unload_if_idle(&self, idle: Duration) -> bool;

    fn state(&self) -> LoadState;

    /// Whether the model file is there (it may still fail to load).
    fn model_available(&self) -> bool;
}

// ── Backend measurement ──────────────────────────────────────────────────────

/// GPU and CPU times of one model on one driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measurement {
    pub gpu_ms: Option<u64>,
    /// `None` when the GPU was so fast that the CPU was not tried.
    pub cpu_ms: Option<u64>,
}

impl Measurement {
    /// The GPU unless the CPU was clearly faster (10 % margin: on a tie the GPU leaves
    /// the processor free for everything else).
    pub fn faster(&self) -> WhisperBackend {
        match COMPILED_GPU {
            Some(backend) if self.prefers_gpu() => backend,
            _ => WhisperBackend::Cpu,
        }
    }

    /// Whether the GPU should be used.
    pub fn prefers_gpu(&self) -> bool {
        match (self.gpu_ms, self.cpu_ms) {
            (Some(gpu), Some(cpu)) => gpu as f64 <= cpu as f64 * 1.1,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }
}

/// Saved measurements by [`measurement_key`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Measurements {
    pub entries: BTreeMap<String, Measurement>,
}

impl Measurements {
    /// Reads `path` (empty when missing or unreadable).
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes `path` atomically.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        crate::settings_store::atomic_write(path, text.as_bytes())?;
        Ok(())
    }
}

/// Identifies a measurement: the model file (name and size), the GPU backend compiled in
/// and the graphics driver version. A new model or driver means measuring again.
pub fn measurement_key(model: &Path, gpu: Option<WhisperBackend>, driver: &str) -> String {
    let name = model
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let size = std::fs::metadata(model).map_or(0, |m| m.len());
    format!(
        "{name}|{size}|{}|{driver}",
        gpu.map_or("cpu", |g| g.label())
    )
}

/// Five seconds of quiet noise and a tone: enough to time a full encoder pass (the part
/// that dominates and is the same for any audio), without bundling a recording.
pub fn probe_audio() -> Vec<f32> {
    let mut seed: u32 = 0x9e37_79b9;
    (0..16_000 * 5)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = (seed as f32 / u32::MAX as f32 - 0.5) * 0.02;
            let tone = 0.05 * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 16_000.0).sin();
            noise + tone
        })
        .collect()
}

// ── whisper.cpp ──────────────────────────────────────────────────────────────

struct Inner {
    model: PathBuf,
    use_gpu: bool,
    ctx: Option<(Arc<WhisperContext>, WhisperBackend)>,
    last_used: Instant,
    failed: Option<String>,
}

/// whisper.cpp, loaded on demand and released when idle.
pub struct WhisperRecognizer {
    inner: Mutex<Inner>,
    /// Held while a model loads (one load at a time).
    loading: Mutex<()>,
    /// Transcriptions running now (never released under them).
    active: AtomicUsize,
    /// Where backend measurements are kept (`None`: never measured, the GPU is used).
    measurements: Option<PathBuf>,
}

impl WhisperRecognizer {
    pub fn new(model: impl Into<PathBuf>, use_gpu: bool, measurements: Option<PathBuf>) -> Self {
        Self {
            inner: Mutex::new(Inner {
                model: model.into(),
                use_gpu,
                ctx: None,
                last_used: Instant::now(),
                failed: None,
            }),
            loading: Mutex::new(()),
            active: AtomicUsize::new(0),
            measurements,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Points at another model or GPU setting; a loaded model that no longer matches is
    /// released (the new one loads with the next transcription).
    pub fn configure(&self, model: &Path, use_gpu: bool) {
        let mut inner = self.lock();
        if inner.model != model || inner.use_gpu != use_gpu {
            inner.model = model.to_path_buf();
            inner.use_gpu = use_gpu;
            inner.ctx = None;
            inner.failed = None;
        }
    }

    pub fn model_path(&self) -> PathBuf {
        self.lock().model.clone()
    }

    /// The loaded context, if any (for "Probar modelo", which then needs no reload).
    pub fn loaded_context(&self) -> Option<Arc<WhisperContext>> {
        self.lock().ctx.as_ref().map(|(ctx, _)| ctx.clone())
    }

    /// The loaded context, loading it first when needed. The state lock is never held
    /// while loading, so the UI can keep asking for the state.
    fn context(&self) -> Result<Arc<WhisperContext>> {
        let _one_load_at_a_time = self.loading.lock().unwrap_or_else(|e| e.into_inner());
        let (model, use_gpu) = {
            let mut inner = self.lock();
            inner.last_used = Instant::now();
            if let Some((ctx, _)) = &inner.ctx {
                return Ok(ctx.clone());
            }
            (inner.model.clone(), inner.use_gpu)
        };
        let started = Instant::now();
        let created = self.create(&model, use_gpu);
        let mut inner = self.lock();
        let current = inner.model == model && inner.use_gpu == use_gpu;
        match created {
            Ok((ctx, backend)) => {
                eprintln!(
                    "[speech] modelo cargado en {:.1} s ({})",
                    started.elapsed().as_secs_f64(),
                    backend.label()
                );
                let ctx = Arc::new(ctx);
                if current {
                    inner.ctx = Some((ctx.clone(), backend));
                    inner.failed = None;
                }
                inner.last_used = Instant::now();
                Ok(ctx)
            }
            Err(e) => {
                if current {
                    inner.failed = Some(format!("{e:#}"));
                }
                Err(e)
            }
        }
    }

    /// Creates a context on the backend that was measured faster (measuring first when
    /// this model and driver were never measured).
    fn create(&self, model: &Path, use_gpu: bool) -> Result<(WhisperContext, WhisperBackend)> {
        if !model.is_file() {
            let model = model.display();
            anyhow::bail!(crate::trf!(
                es: "no existe el modelo {model}",
                en: "the model {model} does not exist"
            ));
        }
        let model_str = model.to_string_lossy();
        let gpu_possible = use_gpu && COMPILED_GPU.is_some() && gpu_device_present();
        let Some(path) = self.measurements.as_ref().filter(|_| gpu_possible) else {
            return crate::transcription::init_whisper(&model_str, use_gpu);
        };
        let key = measurement_key(
            model,
            COMPILED_GPU,
            &crate::models::machine::driver_fingerprint(),
        );
        let mut saved = Measurements::load(path);
        if let Some(measured) = saved.entries.get(&key) {
            return crate::transcription::init_whisper(&model_str, measured.prefers_gpu());
        }
        let (ctx, backend, measured) = measure(&model_str)?;
        eprintln!(
            "[speech] medición: GPU {:?} ms, CPU {:?} ms; se usa {}",
            measured.gpu_ms,
            measured.cpu_ms,
            backend.label()
        );
        saved.entries.insert(key, measured);
        if let Err(e) = saved.save(path) {
            eprintln!("[speech] no se pudo guardar la medición: {e:#}");
        }
        Ok((ctx, backend))
    }
}

/// A GPU that encodes and decodes the probe's full 30-second window faster than this is
/// beyond any processor: the CPU is not tried. Measured: 0.27 s on an RTX 4070 (Vulkan)
/// against 10 s on its 12-thread CPU with Large v3 Turbo. The CPU run cannot be cut
/// short (whisper.cpp only checks for a stop between decoding steps), so skipping it
/// is what keeps the first transcription from waiting for a slow processor.
pub const GPU_CLEARLY_FAST: Duration = Duration::from_millis(1_500);

/// Whether the CPU must be timed too, given the GPU time.
pub fn cpu_needs_measuring(gpu_ms: Option<u64>) -> bool {
    gpu_ms.is_none_or(|gpu| u128::from(gpu) >= GPU_CLEARLY_FAST.as_millis())
}

/// Milliseconds the probe takes on `ctx` (`None` when the engine fails).
fn time_probe(ctx: &WhisperContext, audio: &[f32]) -> Option<u64> {
    let start = Instant::now();
    transcribe_with_prompt(
        ctx,
        audio,
        TranscriptionLanguage::Spanish,
        None,
        |_| {},
        None,
    )
    .ok()
    .map(|_| start.elapsed().as_millis() as u64)
}

/// Times [`probe_audio`] on the GPU and on the CPU and keeps the faster context.
fn measure(model: &str) -> Result<(WhisperContext, WhisperBackend, Measurement)> {
    let audio = probe_audio();
    let gpu = crate::transcription::init_whisper(model, true)
        .ok()
        .filter(|(_, backend)| backend.is_gpu());
    // The first GPU run also builds the driver's shader pipelines (measured: 11.8 s
    // instead of 0.8 s for 51 s of audio on an RTX 4070 with Vulkan): it is a warm-up,
    // and the second run is the real speed.
    let gpu_ms = gpu
        .as_ref()
        .and_then(|(ctx, _)| time_probe(ctx, &audio).and_then(|_| time_probe(ctx, &audio)));
    let cpu = if cpu_needs_measuring(gpu_ms) {
        let (ctx, _) = crate::transcription::init_whisper(model, false)?;
        let ms = time_probe(&ctx, &audio).context(crate::tr!(
            es: "el modelo no transcribe en la CPU",
            en: "the model does not transcribe on the CPU"
        ))?;
        Some((ctx, ms))
    } else {
        None
    };
    let measured = Measurement {
        gpu_ms,
        cpu_ms: cpu.as_ref().map(|(_, ms)| *ms),
    };
    match (gpu, cpu) {
        (Some((ctx, backend)), _) if measured.prefers_gpu() => {
            crate::transcription::note_active_backend(backend);
            Ok((ctx, backend, measured))
        }
        (_, Some((ctx, _))) => {
            crate::transcription::note_active_backend(WhisperBackend::Cpu);
            Ok((ctx, WhisperBackend::Cpu, measured))
        }
        (_, None) => {
            let (ctx, backend) = crate::transcription::init_whisper(model, false)?;
            Ok((ctx, backend, measured))
        }
    }
}

/// Counts a running transcription while alive.
struct Active<'a>(&'a AtomicUsize);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl SpeechRecognizer for WhisperRecognizer {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            engine: Engine::WhisperCpp,
            backend: self.lock().ctx.as_ref().map(|(_, b)| *b),
            timestamps: true,
            prompt: true,
        }
    }

    fn load(&self) -> Result<()> {
        self.context().map(|_| ())
    }

    fn transcribe(&self, job: SpeechJob<'_>) -> Result<Vec<TranscriptSegment>> {
        self.active.fetch_add(1, Ordering::SeqCst);
        let _active = Active(&self.active);
        let ctx = self.context()?;
        let result = transcribe_with_prompt(
            &ctx,
            job.audio,
            job.language,
            job.prompt,
            job.progress,
            job.cancel,
        )
        .map(|(_, segments)| segments);
        self.lock().last_used = Instant::now();
        result
    }

    fn unload(&self) {
        if self.lock().ctx.take().is_some() {
            eprintln!("[speech] modelo liberado de la memoria");
        }
    }

    fn unload_if_idle(&self, idle: Duration) -> bool {
        if self.active.load(Ordering::SeqCst) > 0 {
            return false;
        }
        let mut inner = self.lock();
        if inner.ctx.is_some() && inner.last_used.elapsed() >= idle {
            inner.ctx = None;
            eprintln!("[speech] modelo liberado tras {} s sin uso", idle.as_secs());
            return true;
        }
        false
    }

    fn state(&self) -> LoadState {
        let inner = self.lock();
        match (&inner.ctx, &inner.failed) {
            (Some((_, backend)), _) => LoadState::Loaded(*backend),
            (None, Some(e)) => LoadState::Failed(e.clone()),
            (None, None) => LoadState::Unloaded,
        }
    }

    fn model_available(&self) -> bool {
        self.lock().model.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_model_fails_to_load_and_says_so() {
        let engine = WhisperRecognizer::new("/nonexistent/ggml-x.bin", false, None);
        assert!(!engine.model_available());
        assert_eq!(engine.state(), LoadState::Unloaded);
        assert!(engine.load().is_err());
        assert!(matches!(engine.state(), LoadState::Failed(_)));
        let job = SpeechJob {
            audio: &[0.0; 16],
            language: TranscriptionLanguage::Spanish,
            prompt: None,
            progress: Box::new(|_| {}),
            cancel: None,
        };
        assert!(engine.transcribe(job).is_err());
        assert_eq!(engine.active.load(Ordering::SeqCst), 0);
        // Choosing another model clears the failure.
        engine.configure(Path::new("/nonexistent/other.bin"), false);
        assert_eq!(engine.state(), LoadState::Unloaded);
    }

    #[test]
    fn nothing_is_released_while_unloaded_or_busy() {
        let engine = WhisperRecognizer::new("/nonexistent/ggml-x.bin", false, None);
        assert!(!engine.unload_if_idle(Duration::ZERO));
        engine.active.fetch_add(1, Ordering::SeqCst);
        assert!(!engine.unload_if_idle(Duration::ZERO));
    }

    #[test]
    fn capabilities_describe_whisper() {
        let engine = WhisperRecognizer::new("/x.bin", false, None);
        let caps = engine.capabilities();
        assert_eq!(caps.engine, Engine::WhisperCpp);
        assert_eq!(caps.backend, None);
        assert!(caps.timestamps && caps.prompt);
    }

    #[test]
    fn the_gpu_wins_ties_and_loses_when_clearly_slower() {
        let m = |gpu, cpu| Measurement {
            gpu_ms: gpu,
            cpu_ms: cpu,
        };
        assert!(m(Some(500), Some(4_000)).prefers_gpu());
        assert!(m(Some(1_050), Some(1_000)).prefers_gpu(), "within 10 %");
        assert!(!m(Some(1_500), Some(1_000)).prefers_gpu());
        assert!(!m(None, Some(1_000)).prefers_gpu());
        assert!(m(Some(270), None).prefers_gpu(), "CPU not tried");
        assert_eq!(m(Some(1_500), Some(1_000)).faster(), WhisperBackend::Cpu);
    }

    #[test]
    fn the_cpu_is_only_timed_when_the_gpu_is_not_clearly_fast() {
        assert!(cpu_needs_measuring(None));
        assert!(!cpu_needs_measuring(Some(270)));
        assert!(cpu_needs_measuring(Some(1_500)));
        assert!(cpu_needs_measuring(Some(4_000)));
    }

    #[test]
    fn measurements_are_keyed_by_model_and_driver_and_survive_a_restart() {
        let tmp = tempfile::tempdir().expect("tmp");
        let model = tmp.path().join("ggml-a.bin");
        std::fs::write(&model, [0u8; 12]).expect("model");
        let key = measurement_key(&model, Some(WhisperBackend::Vulkan), "nvidia=550");
        assert_eq!(key, "ggml-a.bin|12|GPU (Vulkan)|nvidia=550");
        assert_ne!(
            key,
            measurement_key(&model, Some(WhisperBackend::Vulkan), "nvidia=560")
        );
        let path = tmp.path().join("speech-backend.toml");
        assert_eq!(Measurements::load(&path), Measurements::default());
        let mut saved = Measurements::default();
        saved.entries.insert(
            key.clone(),
            Measurement {
                gpu_ms: Some(400),
                cpu_ms: Some(3_000),
            },
        );
        saved.save(&path).expect("save");
        assert_eq!(Measurements::load(&path), saved);
        std::fs::write(&path, "not toml [").expect("garbage");
        assert_eq!(Measurements::load(&path), Measurements::default());
    }

    #[test]
    fn the_probe_is_five_quiet_seconds() {
        let audio = probe_audio();
        assert_eq!(audio.len(), 80_000);
        assert!(audio.iter().all(|s| s.abs() < 0.1));
        assert!(audio.iter().any(|s| s.abs() > 0.03));
    }

    /// Manual: measures GPU against CPU once, saves it, and reuses it on the next load.
    ///
    /// `SCRIVANO_BENCH_MODEL=… cargo test --features vulkan --release
    /// backend_is_measured_once -- --ignored --nocapture`
    #[test]
    #[ignore = "manual: needs a model and a GPU build"]
    fn backend_is_measured_once_and_remembered() {
        let model = std::env::var("SCRIVANO_BENCH_MODEL").expect("SCRIVANO_BENCH_MODEL");
        let tmp = tempfile::tempdir().expect("tmp");
        let saved = tmp.path().join("speech-backend.toml");
        let start = Instant::now();
        let engine = WhisperRecognizer::new(&model, true, Some(saved.clone()));
        engine.load().expect("load");
        println!(
            "first load (with measurement): {:.1} s, {:?}",
            start.elapsed().as_secs_f64(),
            engine.state()
        );
        println!("{}", std::fs::read_to_string(&saved).unwrap_or_default());
        engine.unload();
        let start = Instant::now();
        engine.load().expect("load again");
        println!(
            "second load (remembered): {:.1} s, {:?}",
            start.elapsed().as_secs_f64(),
            engine.state()
        );
    }

    /// Manual: loads, transcribes, idles and releases; prints the GPU memory used by
    /// the whole card before, while loaded and after release (`nvidia-smi`).
    ///
    /// `SCRIVANO_BENCH_MODEL=… cargo test --features vulkan --release
    /// speech_engine_releases_gpu_memory -- --ignored --nocapture`
    #[test]
    #[ignore = "manual: needs a model and an NVIDIA card"]
    fn speech_engine_releases_gpu_memory() {
        let used = || {
            std::process::Command::new("nvidia-smi")
                .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default()
        };
        let model = std::env::var("SCRIVANO_BENCH_MODEL").expect("SCRIVANO_BENCH_MODEL");
        let engine = WhisperRecognizer::new(model, true, None);
        println!("VRAM before load: {} MiB", used());
        let segments = engine
            .transcribe(SpeechJob {
                audio: &probe_audio(),
                language: TranscriptionLanguage::Spanish,
                prompt: None,
                progress: Box::new(|_| {}),
                cancel: None,
            })
            .expect("transcribe");
        println!("state: {:?}, {} segments", engine.state(), segments.len());
        println!("VRAM loaded: {} MiB", used());
        std::thread::sleep(Duration::from_millis(200));
        assert!(engine.unload_if_idle(Duration::from_millis(100)));
        std::thread::sleep(Duration::from_millis(500));
        println!("VRAM after release: {} MiB", used());
        assert_eq!(engine.state(), LoadState::Unloaded);
    }
}
