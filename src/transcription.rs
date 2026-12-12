use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

/// Supported languages for transcription
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TranscriptionLanguage {
    Spanish,
    English,
}

impl TranscriptionLanguage {
    pub fn code(&self) -> &'static str {
        match self {
            TranscriptionLanguage::Spanish => "es",
            TranscriptionLanguage::English => "en",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code.to_lowercase().as_str() {
            "es" | "spanish" => Some(TranscriptionLanguage::Spanish),
            "en" | "english" => Some(TranscriptionLanguage::English),
            _ => None,
        }
    }
}

/// Transcript segment with timestamps
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
}

pub fn apply_time_offset(
    segments: &[TranscriptSegment],
    offset_sec: f64,
) -> Vec<TranscriptSegment> {
    segments
        .iter()
        .map(|segment| TranscriptSegment {
            start_sec: segment.start_sec + offset_sec,
            end_sec: segment.end_sec + offset_sec,
            text: segment.text.clone(),
        })
        .collect()
}

/// Upper bound for Whisper CPU threads.
///
/// whisper.cpp scales poorly past ~8-12 threads, and on hybrid (P/E core) CPUs
/// the extra efficiency cores mostly add synchronization overhead.
pub const WHISPER_MAX_THREADS: i32 = 12;

/// Whether this binary was compiled with CUDA support (`--features cuda`).
pub const CUDA_COMPILED: bool = cfg!(feature = "cuda");

/// Whether this binary was compiled with Vulkan support (`--features vulkan`).
pub const VULKAN_COMPILED: bool = cfg!(feature = "vulkan");

/// GPU backend compiled into this binary, if any. CUDA wins when both
/// features are enabled because whisper.cpp then prefers the CUDA device.
pub const COMPILED_GPU: Option<WhisperBackend> = if CUDA_COMPILED {
    Some(WhisperBackend::Cuda)
} else if VULKAN_COMPILED {
    Some(WhisperBackend::Vulkan)
} else {
    None
};

/// Compute backend Whisper runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhisperBackend {
    Cpu,
    Cuda,
    Vulkan,
}

impl WhisperBackend {
    /// Short user-facing label (e.g. for a status line in the UI).
    pub fn label(&self) -> &'static str {
        match self {
            WhisperBackend::Cpu => "CPU",
            WhisperBackend::Cuda => "GPU (CUDA)",
            WhisperBackend::Vulkan => "GPU (Vulkan)",
        }
    }

    /// Whether this backend runs on a graphics card.
    pub fn is_gpu(&self) -> bool {
        !matches!(self, WhisperBackend::Cpu)
    }

    /// Compact code used to publish the active backend across threads.
    pub fn code(&self) -> u8 {
        match self {
            WhisperBackend::Cpu => 0,
            WhisperBackend::Cuda => 1,
            WhisperBackend::Vulkan => 2,
        }
    }

    /// Inverse of [`WhisperBackend::code`]; unknown codes map to the CPU.
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => WhisperBackend::Cuda,
            2 => WhisperBackend::Vulkan,
            _ => WhisperBackend::Cpu,
        }
    }
}

/// Backend to use for a context, given the user setting, the GPU backend
/// compiled into the binary (if any), and whether a GPU device is actually
/// usable at runtime. Otherwise Whisper runs on the CPU.
pub fn resolve_backend(
    use_gpu_requested: bool,
    compiled_gpu: Option<WhisperBackend>,
    gpu_device_present: bool,
) -> WhisperBackend {
    match compiled_gpu {
        Some(gpu) if use_gpu_requested && gpu_device_present && gpu.is_gpu() => gpu,
        _ => WhisperBackend::Cpu,
    }
}

/// Whether ggml registered at least one GPU device (e.g. CUDA or Vulkan found
/// a driver and a compatible GPU).
///
/// whisper.cpp silently runs on the CPU when no GPU device exists, so this is
/// queried up front to report the real backend instead of the requested one.
#[cfg(any(feature = "cuda", feature = "vulkan"))]
pub fn gpu_device_present() -> bool {
    use whisper_rs_sys::{
        ggml_backend_dev_count, ggml_backend_dev_get, ggml_backend_dev_type,
        ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_GPU as DEVICE_TYPE_GPU,
    };

    // SAFETY: the ggml backend registry is a process-wide static initialized
    // on first use. `index` is always below `ggml_backend_dev_count()`, and the
    // returned device handle is owned by the registry and only read here.
    unsafe {
        (0..ggml_backend_dev_count()).any(|index| {
            let device = ggml_backend_dev_get(index);
            !device.is_null() && ggml_backend_dev_type(device) == DEVICE_TYPE_GPU
        })
    }
}

/// Whether ggml registered at least one GPU device. Always `false` in builds
/// without a GPU feature (`cuda` or `vulkan`).
#[cfg(not(any(feature = "cuda", feature = "vulkan")))]
pub fn gpu_device_present() -> bool {
    false
}

/// Number of Whisper threads for `available` logical CPUs: all of them up to
/// [`WHISPER_MAX_THREADS`], and never fewer than one.
pub fn whisper_thread_count(available: usize) -> i32 {
    let available = i32::try_from(available).unwrap_or(i32::MAX);
    available.clamp(1, WHISPER_MAX_THREADS)
}

/// Map whisper.cpp's raw progress value to the 0–99 range.
/// 100 is reserved for the final report, sent once segments are extracted.
pub fn whisper_progress_to_percent(raw: i32) -> i32 {
    raw.clamp(0, 99)
}

static ACTIVE_BACKEND: AtomicU8 = AtomicU8::new(0);

/// Backend of the most recently initialized Whisper context.
pub fn active_backend() -> WhisperBackend {
    WhisperBackend::from_code(ACTIVE_BACKEND.load(Ordering::Relaxed))
}

fn create_context(model_path: &str, use_gpu: bool) -> Result<WhisperContext> {
    let mut params = WhisperContextParameters::default();
    params.use_gpu(use_gpu);
    WhisperContext::new_with_params(model_path, params)
        .with_context(|| format!("Failed to load Whisper model '{}'", model_path))
}

/// Initialize a Whisper context for the model at `model_path`.
///
/// `use_gpu` comes from the `whisper_use_gpu` setting. It only has an effect
/// when the binary was built with a GPU feature (`cuda` or `vulkan`) and a GPU device is
/// present; otherwise the CPU is used. If GPU initialization fails, the
/// context is created again on the CPU.
///
/// # Errors
/// Returns an error when the model cannot be loaded on any backend
/// (e.g. the file is missing or corrupt).
pub fn init_whisper(model_path: &str, use_gpu: bool) -> Result<(WhisperContext, WhisperBackend)> {
    let gpu_compiled = COMPILED_GPU.is_some();
    let gpu_present = gpu_compiled && use_gpu && gpu_device_present();
    if gpu_compiled && use_gpu && !gpu_present {
        eprintln!("[whisper] GPU requested but no compatible GPU is available. Using CPU.");
    }

    let (ctx, backend) = match resolve_backend(use_gpu, COMPILED_GPU, gpu_present) {
        WhisperBackend::Cpu => (create_context(model_path, false)?, WhisperBackend::Cpu),
        gpu => match create_context(model_path, true) {
            Ok(ctx) => (ctx, gpu),
            Err(e) => {
                eprintln!(
                    "[whisper] {} init failed: {:#}. Falling back to CPU.",
                    gpu.label(),
                    e
                );
                (create_context(model_path, false)?, WhisperBackend::Cpu)
            }
        },
    };

    ACTIVE_BACKEND.store(backend.code(), Ordering::Relaxed);
    eprintln!(
        "[whisper] backend: {} (gpu compiled: {}, gpu requested: {})",
        backend.label(),
        COMPILED_GPU.map_or("none", |gpu| gpu.label()),
        use_gpu
    );
    Ok((ctx, backend))
}

/// Transcribe `audio` (16 kHz mono f32) using the given Whisper context.
/// Returns both the full text and individual segments with timestamps.
///
/// `progress_cb` is called with values 0–100 as transcription progresses,
/// driven by whisper.cpp's own progress reports. 100 is sent exactly once,
/// after the segments have been extracted.
pub fn transcribe_with_segments<F>(
    ctx: &WhisperContext,
    audio: &[f32],
    language: TranscriptionLanguage,
    progress_cb: F,
) -> Result<(String, Vec<TranscriptSegment>)>
where
    F: Fn(i32) + Send + 'static,
{
    transcribe_with_segments_cancellable(ctx, audio, language, progress_cb, None)
}

/// [`transcribe_with_segments`] that stops early (with an error) once `cancel` is set.
pub fn transcribe_with_segments_cancellable<F>(
    ctx: &WhisperContext,
    audio: &[f32],
    language: TranscriptionLanguage,
    progress_cb: F,
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
) -> Result<(String, Vec<TranscriptSegment>)>
where
    F: Fn(i32) + Send + 'static,
{
    let cb = Arc::new(progress_cb);
    cb(0);

    let mut state = ctx
        .create_state()
        .context("Failed to create Whisper state")?;

    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });

    params.set_language(Some(language.code()));

    let available = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    params.set_n_threads(whisper_thread_count(available));
    params.set_no_context(true);
    params.set_audio_ctx(0);

    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    // Printing only; segment timestamps are computed regardless.
    params.set_print_timestamps(false);
    params.set_translate(false);

    let cb_progress = Arc::clone(&cb);
    params.set_progress_callback_safe(move |raw: i32| {
        cb_progress(whisper_progress_to_percent(raw));
    });
    if let Some(cancel) = cancel.clone() {
        // whisper-rs 0.15 stores the closure as `Box<dyn FnMut() -> bool>` but its C
        // trampoline reads the pointer back as the closure's own type. Passing a closure
        // that already *is* a `Box<dyn FnMut() -> bool>` makes both types identical; a
        // plain closure would be read as the wrong type (and aborted the run with -6).
        let abort: Box<dyn FnMut() -> bool> =
            Box::new(move || cancel.load(std::sync::atomic::Ordering::Relaxed));
        params.set_abort_callback_safe(abort);
    }

    state
        .full(params, audio)
        .context("Failed to run Whisper transcription")?;
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
        anyhow::bail!("Transcription cancelled");
    }

    // Collect segments with timestamps
    let mut segments = Vec::new();
    let mut full_text = String::new();
    let num_segments = state.full_n_segments();

    for i in 0..num_segments {
        if let Some(segment) = state.get_segment(i) {
            let seg_text = segment.to_string();
            let seg_text = seg_text.trim();
            if seg_text.is_empty() {
                continue;
            }

            // Get timestamps (in centiseconds, convert to seconds)
            let start = segment.start_timestamp() as f64 / 100.0;
            let end = segment.end_timestamp() as f64 / 100.0;

            segments.push(TranscriptSegment {
                start_sec: start,
                end_sec: end,
                text: seg_text.to_string(),
            });

            if !full_text.is_empty() {
                full_text.push(' ');
            }
            full_text.push_str(seg_text);
        }
    }

    cb(100);
    Ok((full_text, segments))
}

/// Transcribe `audio` (16 kHz mono f32) using the given Whisper context.
/// Legacy function for backward compatibility - returns only text.
///
/// `progress_cb` is called with values 0–100 as transcription progresses.
pub fn transcribe<F>(ctx: &WhisperContext, audio: &[f32], progress_cb: F) -> Result<String>
where
    F: Fn(i32) + Send + 'static,
{
    let (text, _) =
        transcribe_with_segments(ctx, audio, TranscriptionLanguage::Spanish, progress_cb)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_codes_are_correct() {
        assert_eq!(TranscriptionLanguage::Spanish.code(), "es");
        assert_eq!(TranscriptionLanguage::English.code(), "en");
    }

    #[test]
    fn language_from_code_works() {
        assert_eq!(
            TranscriptionLanguage::from_code("es"),
            Some(TranscriptionLanguage::Spanish)
        );
        assert_eq!(
            TranscriptionLanguage::from_code("en"),
            Some(TranscriptionLanguage::English)
        );
    }

    #[test]
    fn apply_time_offset_converts_chunk_relative_to_session_absolute() {
        let input = vec![TranscriptSegment {
            start_sec: 0.2,
            end_sec: 1.5,
            text: "hola".to_string(),
        }];

        let output = apply_time_offset(&input, 20.0);
        assert_eq!(output[0].start_sec, 20.2);
        assert_eq!(output[0].end_sec, 21.5);
        assert_eq!(output[0].text, "hola");
    }

    #[test]
    fn whisper_thread_count_uses_all_cores_on_small_machines() {
        assert_eq!(whisper_thread_count(4), 4);
        assert_eq!(whisper_thread_count(8), 8);
    }

    #[test]
    fn whisper_thread_count_is_capped_on_large_machines() {
        assert_eq!(whisper_thread_count(20), WHISPER_MAX_THREADS);
        assert_eq!(whisper_thread_count(128), WHISPER_MAX_THREADS);
    }

    #[test]
    fn whisper_thread_count_never_returns_zero() {
        assert_eq!(whisper_thread_count(0), 1);
        assert_eq!(whisper_thread_count(1), 1);
    }

    #[test]
    fn resolve_backend_uses_compiled_gpu_only_when_requested_and_present() {
        let cuda = Some(WhisperBackend::Cuda);
        let vulkan = Some(WhisperBackend::Vulkan);
        assert_eq!(resolve_backend(true, cuda, true), WhisperBackend::Cuda);
        assert_eq!(resolve_backend(true, vulkan, true), WhisperBackend::Vulkan);
        assert_eq!(resolve_backend(false, vulkan, true), WhisperBackend::Cpu);
        assert_eq!(resolve_backend(true, None, true), WhisperBackend::Cpu);
        assert_eq!(resolve_backend(false, None, false), WhisperBackend::Cpu);
    }

    #[test]
    fn resolve_backend_falls_back_to_cpu_without_gpu_device() {
        // GPU build, GPU requested, but no usable device/driver.
        assert_eq!(
            resolve_backend(true, Some(WhisperBackend::Cuda), false),
            WhisperBackend::Cpu
        );
        assert_eq!(
            resolve_backend(true, Some(WhisperBackend::Vulkan), false),
            WhisperBackend::Cpu
        );
    }

    #[test]
    fn resolve_backend_never_returns_cpu_as_a_gpu() {
        assert_eq!(
            resolve_backend(true, Some(WhisperBackend::Cpu), true),
            WhisperBackend::Cpu
        );
    }

    #[test]
    fn backend_labels_are_user_facing() {
        assert_eq!(WhisperBackend::Cuda.label(), "GPU (CUDA)");
        assert_eq!(WhisperBackend::Vulkan.label(), "GPU (Vulkan)");
        assert_eq!(WhisperBackend::Cpu.label(), "CPU");
    }

    #[test]
    fn active_backend_round_trips_every_backend() {
        for backend in [
            WhisperBackend::Cpu,
            WhisperBackend::Cuda,
            WhisperBackend::Vulkan,
        ] {
            assert_eq!(WhisperBackend::from_code(backend.code()), backend);
        }
        assert_eq!(WhisperBackend::from_code(255), WhisperBackend::Cpu);
    }

    #[test]
    fn gpu_backends_report_is_gpu() {
        assert!(WhisperBackend::Cuda.is_gpu());
        assert!(WhisperBackend::Vulkan.is_gpu());
        assert!(!WhisperBackend::Cpu.is_gpu());
    }

    #[test]
    fn progress_is_clamped_below_completion() {
        assert_eq!(whisper_progress_to_percent(-5), 0);
        assert_eq!(whisper_progress_to_percent(0), 0);
        assert_eq!(whisper_progress_to_percent(42), 42);
        // 100 is reserved for "segments extracted", reported once at the end.
        assert_eq!(whisper_progress_to_percent(100), 99);
        assert_eq!(whisper_progress_to_percent(250), 99);
    }

    /// Manual benchmark: real-time factor (processing secs / audio secs).
    ///
    /// ```bash
    /// SCRIVANO_BENCH_WAV=/path/to/16k-mono.wav \
    ///   cargo test --release transcribe_benchmark_rtf -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "manual benchmark: requires GGML model and SCRIVANO_BENCH_WAV"]
    fn transcribe_benchmark_rtf() {
        let wav_path = std::env::var("SCRIVANO_BENCH_WAV").expect("set SCRIVANO_BENCH_WAV");
        let model = std::env::var("SCRIVANO_BENCH_MODEL")
            .unwrap_or_else(|_| "models/ggml-medium-q5_0.bin".to_string());
        let use_gpu = std::env::var("SCRIVANO_BENCH_GPU").map_or(true, |v| v != "0");

        let mut reader = hound::WavReader::open(&wav_path).expect("open wav");
        let spec = reader.spec();
        assert_eq!(spec.sample_rate, 16_000, "benchmark expects 16 kHz audio");
        assert_eq!(spec.channels, 1, "benchmark expects mono audio");
        let audio: Vec<f32> = reader
            .samples::<i16>()
            .map(|s| s.expect("sample") as f32 / i16::MAX as f32)
            .collect();
        let audio_secs = audio.len() as f64 / 16_000.0;

        let load_start = std::time::Instant::now();
        let (ctx, backend) = init_whisper(&model, use_gpu).expect("model must load");
        let load_secs = load_start.elapsed().as_secs_f64();

        let progress = Arc::new(std::sync::Mutex::new(Vec::new()));
        let progress_sink = Arc::clone(&progress);
        let start = std::time::Instant::now();
        let (text, segments) =
            transcribe_with_segments(&ctx, &audio, TranscriptionLanguage::Spanish, move |p| {
                progress_sink.lock().expect("progress lock").push(p);
            })
            .expect("transcription");
        let secs = start.elapsed().as_secs_f64();

        let progress = progress.lock().expect("progress lock");
        println!(
            "backend={} threads={} audio={:.1}s load={:.2}s transcribe={:.2}s RTF={:.3} \
             segments={} progress={:?}",
            backend.label(),
            whisper_thread_count(std::thread::available_parallelism().map_or(1, |n| n.get())),
            audio_secs,
            load_secs,
            secs,
            secs / audio_secs,
            segments.len(),
            *progress
        );
        println!("text: {}", text);
        assert_eq!(progress.last(), Some(&100));
        assert!(
            progress.windows(2).all(|w| w[0] <= w[1]),
            "progress must be monotonic"
        );
    }

    #[test]
    #[ignore = "requires GGML model on disk"]
    fn transcribe_silence_returns_string() {
        let (ctx, _) = init_whisper("models/ggml-medium-q5_0.bin", false)
            .expect("model must load in ignored test");
        let silence = vec![0.0_f32; 16_000 * 2];
        let result = transcribe(&ctx, &silence, |_| {});
        assert!(result.is_ok(), "transcribe must return Ok for silence");
    }

    #[test]
    #[ignore = "requires GGML model on disk"]
    fn transcribe_empty_audio_does_not_panic() {
        let (ctx, _) = init_whisper("models/ggml-medium-q5_0.bin", false)
            .expect("model must load in ignored test");
        let result = transcribe(&ctx, &[], |_| {});
        let _ = result;
    }
}
