//! The background worker: one thread that runs queued jobs one at a time with its own
//! SQLite connection, so neither the UI nor the capture ever waits for it. It pauses
//! while a capture is running, resumes jobs interrupted by a quit or a crash on start,
//! and chains the AI stages after the text exists.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use anyhow::Context;

use super::artifacts::{self, NewArtifact};
use super::chatgpt::{ChatGptBackend, Endpoints};
use super::embedded::{EmbeddedConfig, EmbeddedLlama};
use super::extract::{self, ExtractError, RunContext, SourceSegment};
use super::jobs::{self, JobEvent, JobRow, Stage};
use super::llm::{
    check_endpoint, ConsentGate, LlmError, OllamaBackend, OutboundPreview, TextGenerator,
};
use super::model::ArtifactKind;
use super::openai_compat::{OpenAiCompatibleBackend, ServerConfig};
use super::prompts::{PromptStore, PromptText};
use super::remote::{RemoteBackend, RemoteConfig};
use super::text::stable_hash;
use super::voices::{self, VoiceNames};
use crate::capture::assemble::{read_track_16k, WhisperInput};
use crate::capture::loudness::prepare_for_whisper;
use crate::credentials::Credentials;
use crate::database::{Database, NewSegment, TranscriptSegment};
use crate::gpu_lease::{GpuCoordinator, GpuUser};
use crate::processing::{merge_segments, tracks_of_recording, TrackSegment, SILENT_TRACK_PEAK};
use crate::settings_store::AiProvider;
use crate::speech::{SpeechJob, SpeechRecognizer, IDLE_UNLOAD};
use crate::speech_regions::{self, Window};
use crate::transcript_view::format_offset;
use crate::transcription::{snap_starts_to_speech, vocabulary_prompt, TranscriptionLanguage};

/// Artifacts created automatically once a transcript exists (the others on request).
pub const AUTO_KINDS: [ArtifactKind; 3] = [
    ArtifactKind::Executive,
    ArtifactKind::Tasks,
    ArtifactKind::Decisions,
];

/// Everything the jobs need from the settings.
#[derive(Clone, Default)]
pub struct WorkerConfig {
    pub db_path: PathBuf,
    /// Speech to text (`None` in tests that never transcribe).
    pub speech: Option<Arc<dyn SpeechRecognizer>>,
    pub language: String,
    /// Model that corrects the transcript (`None` = keep Whisper's text).
    pub correction_model: Option<String>,
    /// Model for titles, summaries, tasks, decisions and questions (`None` = no AI).
    pub ai_model: Option<String>,
    /// Which AI answers (the embedded model, Ollama or a local OpenAI-compatible server).
    pub provider: Option<AiProvider>,
    /// The embedded model and how to run it (`None` = not installed).
    pub embedded: Option<EmbeddedConfig>,
    /// The local OpenAI-compatible server.
    pub server: ServerConfig,
    /// The remote OpenAI-compatible server or OpenRouter (its key read from the keyring).
    pub remote: RemoteConfig,
    pub ollama_host: String,
    pub ollama_port: u16,
    /// The person enabled a provider outside this computer.
    pub allow_remote: bool,
    /// Prompts edited in Ajustes → Prompts (and their template versions).
    pub prompts: Arc<PromptStore>,
    /// Context window chosen in Ajustes → IA (`None` = what the model says).
    pub context_tokens: Option<usize>,
    /// Time limit of one AI request (`None` = the default).
    pub timeout_secs: Option<u64>,
    /// Results created after the transcript (`None` = [`AUTO_KINDS`]; empty = manual).
    pub auto_kinds: Option<Vec<ArtifactKind>>,
    /// Names and terms passed to Whisper as its initial prompt.
    pub glossary: String,
}

impl WorkerConfig {
    fn auto_kinds(&self) -> Vec<ArtifactKind> {
        self.auto_kinds
            .clone()
            .unwrap_or_else(|| AUTO_KINDS.to_vec())
    }
}

impl PartialEq for WorkerConfig {
    fn eq(&self, other: &Self) -> bool {
        self.db_path == other.db_path
            && self.prompts == other.prompts
            && self.context_tokens == other.context_tokens
            && self.timeout_secs == other.timeout_secs
            && self.auto_kinds == other.auto_kinds
            && self.glossary == other.glossary
            && match (&self.speech, &other.speech) {
                // Same engine (data pointers only: vtables may be duplicated).
                (Some(a), Some(b)) => std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b)),
                (None, None) => true,
                _ => false,
            }
            && self.language == other.language
            && self.correction_model == other.correction_model
            && self.ai_model == other.ai_model
            && self.provider == other.provider
            && self.embedded == other.embedded
            && self.server == other.server
            && self.remote == other.remote
            && self.ollama_host == other.ollama_host
            && self.ollama_port == other.ollama_port
            && self.allow_remote == other.allow_remote
    }
}

/// Builds the model backend for a configuration (replaced in tests).
pub type BackendFactory =
    Arc<dyn Fn(&WorkerConfig) -> Result<Arc<dyn TextGenerator>, LlmError> + Send + Sync>;

/// Ollama behind the privacy checks, asking `gate` before any remote request.
pub fn ollama_factory(gate: Arc<dyn ConsentGate>) -> BackendFactory {
    Arc::new(move |config: &WorkerConfig| ollama_backend(config, gate.clone()))
}

fn ollama_backend(
    config: &WorkerConfig,
    gate: Arc<dyn ConsentGate>,
) -> Result<Arc<dyn TextGenerator>, LlmError> {
    let endpoint = check_endpoint(&config.ollama_host, config.ollama_port, config.allow_remote)?;
    let mut backend = OllamaBackend::new(endpoint, gate);
    if let Some(secs) = config.timeout_secs {
        backend = backend.with_timeout(Duration::from_secs(secs));
    }
    Ok(Arc::new(backend) as Arc<dyn TextGenerator>)
}

/// The backend of the chosen provider. The embedded AI is kept between jobs (its
/// sidecar and loaded model are reused) until its configuration changes.
pub fn provider_factory(gate: Arc<dyn ConsentGate>, credentials: Credentials) -> BackendFactory {
    let embedded: Arc<Mutex<Option<Arc<EmbeddedLlama>>>> = Arc::default();
    Arc::new(move |config: &WorkerConfig| match config.provider {
        None | Some(AiProvider::Ollama) => ollama_backend(config, gate.clone()),
        Some(AiProvider::RemoteOpenAi | AiProvider::OpenRouter) => {
            let mut backend = RemoteBackend::new(&config.remote, gate.clone())?;
            if let Some(secs) = config.timeout_secs {
                backend = backend.with_timeout(Duration::from_secs(secs));
            }
            Ok(Arc::new(backend) as Arc<dyn TextGenerator>)
        }
        Some(AiProvider::ChatGpt) => {
            let mut backend =
                ChatGptBackend::new(Endpoints::default(), credentials.clone(), gate.clone())?;
            if let Some(secs) = config.timeout_secs {
                backend = backend.with_timeout(Duration::from_secs(secs));
            }
            Ok(Arc::new(backend) as Arc<dyn TextGenerator>)
        }
        Some(AiProvider::OpenAiCompatible) => {
            let mut backend = OpenAiCompatibleBackend::new(&config.server, gate.clone())?;
            if let Some(secs) = config.timeout_secs {
                backend = backend.with_timeout(Duration::from_secs(secs));
            }
            Ok(Arc::new(backend) as Arc<dyn TextGenerator>)
        }
        Some(AiProvider::Embedded) => {
            let wanted = config.embedded.clone().ok_or_else(|| {
                LlmError::Embedded(
                    tr!(
                        es: "Descarga un modelo de la IA integrada en Ajustes → IA y vuelve a \
                     intentarlo.",
                        en: "Download an integrated AI model in Settings > AI and try again."
                    )
                    .to_string(),
                )
            })?;
            let mut slot = embedded.lock().map_err(|_| {
                LlmError::Embedded(
                    tr!(
                        es: "La IA integrada no responde.",
                        en: "The integrated AI is not responding."
                    )
                    .to_string(),
                )
            })?;
            if let Some(current) = slot.as_ref().filter(|l| *l.config() == wanted) {
                return Ok(current.clone() as Arc<dyn TextGenerator>);
            }
            let llama = Arc::new(EmbeddedLlama::coordinated(wanted, GpuCoordinator::shared()));
            *slot = Some(llama.clone());
            Ok(llama as Arc<dyn TextGenerator>)
        }
    })
}

/// What the worker is doing now (for the UI).
#[derive(Debug, Clone, PartialEq)]
pub struct Activity {
    pub job_id: i64,
    pub recording_id: i64,
    pub stage: Stage,
    pub kind: Option<String>,
    /// 0–100, or -1 when unknown.
    pub progress: i32,
}

impl Activity {
    /// Plain description for the processing card.
    pub fn label(&self) -> String {
        match (self.stage, self.kind.as_deref()) {
            (Stage::Transcribe, _) => {
                tr!(es: "Convirtiendo la voz en texto…", en: "Turning speech into text…")
                    .to_string()
            }
            (Stage::Correct, _) => tr!(
                es: "Corrigiendo el texto con la IA local…",
                en: "Correcting the text with local AI…"
            )
            .to_string(),
            (Stage::Summarize, Some("title")) => tr!(
                es: "Poniendo título y etiquetas…",
                en: "Adding a title and tags…"
            )
            .to_string(),
            (_, Some(kind)) => match ArtifactKind::from_key(kind) {
                Some(k) => {
                    let name = k.label();
                    trf!(
                        es: "Creando «{name}» con la IA local…",
                        en: "Creating \"{name}\" with local AI…"
                    )
                }
                None => working_label(),
            },
            _ => working_label(),
        }
    }
}

fn working_label() -> String {
    tr!(es: "Trabajando con la IA local…", en: "Working with local AI…").to_string()
}

struct Shared {
    config: Mutex<WorkerConfig>,
    factory: BackendFactory,
    wake: (Mutex<bool>, Condvar),
    activity: Mutex<Option<Activity>>,
    progress: AtomicI32,
    cancel: AtomicBool,
    paused: AtomicBool,
    shutdown: AtomicBool,
    /// Set when stored data changed (the UI reloads and clears it).
    changed: AtomicBool,
    /// The thread left its loop (after a shutdown).
    finished: AtomicBool,
    handle: Mutex<Option<std::thread::JoinHandle<()>>>,
    notify: Box<dyn Fn() + Send + Sync>,
}

/// Handle shared by the UI.
#[derive(Clone)]
pub struct Worker {
    shared: Arc<Shared>,
}

impl Worker {
    /// Starts the worker thread. Jobs left running by a previous run are queued again.
    pub fn start(
        config: WorkerConfig,
        factory: BackendFactory,
        notify: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        let shared = Arc::new(Shared {
            config: Mutex::new(config),
            factory,
            wake: (Mutex::new(false), Condvar::new()),
            activity: Mutex::new(None),
            progress: AtomicI32::new(-1),
            cancel: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            changed: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            handle: Mutex::new(None),
            notify,
        });
        let worker = Worker {
            shared: shared.clone(),
        };
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("notebook-worker".into())
            .spawn(move || {
                run_loop(&thread_shared);
                thread_shared.finished.store(true, Ordering::SeqCst);
            });
        match spawned {
            Ok(handle) => {
                if let Ok(mut slot) = shared.handle.lock() {
                    *slot = Some(handle);
                }
            }
            Err(e) => {
                eprintln!("[worker] no se pudo iniciar: {e}");
                shared.finished.store(true, Ordering::SeqCst);
            }
        }
        worker
    }

    /// Replaces the configuration when it changed (cheap to call every frame).
    pub fn update_config(&self, config: WorkerConfig) {
        if let Ok(mut current) = self.shared.config.lock() {
            if *current != config {
                *current = config;
                drop(current);
                self.wake();
            }
        }
    }

    pub fn config(&self) -> WorkerConfig {
        self.shared
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    /// Model backend for interactive requests (questions).
    pub fn backend(&self) -> Result<Arc<dyn TextGenerator>, LlmError> {
        (self.shared.factory)(&self.config())
    }

    /// Jobs wait while a capture is running (they never compete with it).
    pub fn set_paused(&self, paused: bool) {
        let was = self.shared.paused.swap(paused, Ordering::SeqCst);
        if was && !paused {
            self.wake();
        }
    }

    pub fn wake(&self) {
        let (lock, cvar) = &self.shared.wake;
        if let Ok(mut flag) = lock.lock() {
            *flag = true;
            cvar.notify_all();
        }
    }

    pub fn activity(&self) -> Option<Activity> {
        let mut activity = self.shared.activity.lock().ok()?.clone()?;
        activity.progress = self.shared.progress.load(Ordering::SeqCst);
        Some(activity)
    }

    /// Cancels the running job if it is `job_id`.
    pub fn cancel(&self, job_id: i64) {
        if self.activity().is_some_and(|a| a.job_id == job_id) {
            self.shared.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// `true` once after stored data changed.
    pub fn take_changed(&self) -> bool {
        self.shared.changed.swap(false, Ordering::SeqCst)
    }

    pub fn shutdown(&self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.cancel.store(true, Ordering::SeqCst);
        self.wake();
    }

    /// Closing the app: stops the running job so it goes back to the queue (it runs
    /// again on the next start) and waits up to `timeout` for the thread. Returns
    /// `true` when it ended in time. If it did not (a request to the AI that cannot be
    /// interrupted), the job is still marked as running and is resumed on next start.
    pub fn shutdown_and_wait(&self, timeout: Duration) -> bool {
        self.shutdown();
        let deadline = std::time::Instant::now() + timeout;
        while !self.shared.finished.load(Ordering::SeqCst) {
            if std::time::Instant::now() >= deadline {
                eprintln!("[worker] el trabajo en curso seguirá al volver a abrir Scrivano");
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(handle) = self.shared.handle.lock().ok().and_then(|mut h| h.take()) {
            let _ = handle.join();
        }
        true
    }
}

fn run_loop(shared: &Shared) {
    let db_path = shared
        .config
        .lock()
        .map(|c| c.db_path.clone())
        .unwrap_or_default();
    let db = match Database::open(&db_path) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("[worker] no se pudo abrir la biblioteca: {e}");
            return;
        }
    };
    match jobs::resume_interrupted(db.conn()) {
        Ok(n) if n > 0 => eprintln!("[worker] {n} trabajos interrumpidos vuelven a la cola"),
        Ok(_) => {}
        Err(e) => eprintln!("[worker] no se pudieron reanudar trabajos: {e}"),
    }
    while !shared.shutdown.load(Ordering::SeqCst) {
        let claimed = if shared.paused.load(Ordering::SeqCst) {
            None
        } else {
            jobs::claim_next(db.conn()).unwrap_or_else(|e| {
                eprintln!("[worker] no se pudo leer la cola: {e}");
                None
            })
        };
        let Some(job) = claimed else {
            // Nothing queued: a model that has been idle long enough leaves memory (and
            // the graphics card) until the next transcription.
            let speech = shared.config.lock().ok().and_then(|c| c.speech.clone());
            if let Some(speech) = speech {
                if speech.unload_if_idle(IDLE_UNLOAD) {
                    GpuCoordinator::shared().forget(GpuUser::Speech);
                }
            }
            let (lock, cvar) = &shared.wake;
            if let Ok(mut flag) = lock.lock() {
                if !*flag {
                    flag = cvar
                        .wait_timeout(flag, Duration::from_secs(3))
                        .map(|(g, _)| g)
                        .unwrap_or_else(|e| e.into_inner().0);
                }
                *flag = false;
            }
            continue;
        };
        let config = shared.config.lock().map(|c| c.clone()).unwrap_or_default();
        shared.cancel.store(false, Ordering::SeqCst);
        shared.progress.store(-1, Ordering::SeqCst);
        if let Ok(mut a) = shared.activity.lock() {
            *a = Some(Activity {
                job_id: job.id,
                recording_id: job.recording_id,
                stage: job.stage,
                kind: job.kind.clone(),
                progress: -1,
            });
        }
        shared.changed.store(true, Ordering::SeqCst);
        (shared.notify)();
        let backend = (shared.factory)(&config);
        let env = JobEnv {
            config: &config,
            backend: backend.as_ref().map(|b| b.as_ref()).map_err(Clone::clone),
            cancel: &shared.cancel,
            progress: &|pct| {
                shared.progress.store(pct, Ordering::SeqCst);
                (shared.notify)();
            },
        };
        let result = run_job(&db, &job, &env);
        let outcome = match result {
            Ok(()) => jobs::apply(db.conn(), job.id, JobEvent::Succeed).map(|_| ()),
            // Stopped because the app is closing: back to the queue, not cancelled.
            Err(StageError::Cancelled) if shared.shutdown.load(Ordering::SeqCst) => {
                jobs::apply(db.conn(), job.id, JobEvent::Interrupt).map(|_| ())
            }
            Err(StageError::Cancelled) => {
                jobs::apply(db.conn(), job.id, JobEvent::Cancel).map(|_| ())
            }
            Err(StageError::Failed {
                message,
                recoverable,
            }) => {
                eprintln!("[worker] trabajo {} ({}) falló", job.id, job.stage.key());
                jobs::fail(db.conn(), job.id, &message, recoverable)
            }
        };
        if let Err(e) = outcome {
            eprintln!("[worker] no se pudo guardar el estado del trabajo: {e}");
        }
        if let Ok(mut a) = shared.activity.lock() {
            *a = None;
        }
        shared.changed.store(true, Ordering::SeqCst);
        (shared.notify)();
    }
}

/// Inputs of one job run.
pub struct JobEnv<'a> {
    pub config: &'a WorkerConfig,
    pub backend: Result<&'a dyn TextGenerator, LlmError>,
    pub cancel: &'a AtomicBool,
    pub progress: &'a dyn Fn(i32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageError {
    Cancelled,
    Failed { message: String, recoverable: bool },
}

impl StageError {
    fn failed(message: impl Into<String>) -> Self {
        StageError::Failed {
            message: message.into(),
            recoverable: true,
        }
    }
}

impl From<ExtractError> for StageError {
    fn from(e: ExtractError) -> Self {
        match e {
            ExtractError::Cancelled => StageError::Cancelled,
            ExtractError::Empty => StageError::Failed {
                message: e.to_string(),
                recoverable: false,
            },
            ExtractError::Llm(llm) => StageError::failed(llm.to_string()),
        }
    }
}

fn db_error(e: impl std::fmt::Display) -> StageError {
    eprintln!("[worker] error de la biblioteca: {e}");
    StageError::failed(tr!(
        es: "No se pudo guardar en la biblioteca. Inténtalo de nuevo.",
        en: "Could not save to the library. Try again."
    ))
}

/// Runs one job to completion (idempotent: running it again gives the same result).
pub fn run_job(db: &Database, job: &JobRow, env: &JobEnv<'_>) -> Result<(), StageError> {
    match job.stage {
        Stage::Transcribe => {
            transcribe(db, job.recording_id, env)?;
            chain_after_text(db, job.recording_id, env.config, true)
        }
        Stage::Correct => {
            correct(db, job.recording_id, env)?;
            chain_after_text(db, job.recording_id, env.config, false)
        }
        Stage::Summarize if job.kind.as_deref() == Some("title") => {
            title(db, job.recording_id, env)
        }
        Stage::Summarize | Stage::Extract => {
            let kind = job
                .kind
                .as_deref()
                .and_then(ArtifactKind::from_key)
                .ok_or_else(|| StageError::Failed {
                    message: tr!(es: "Trabajo desconocido.", en: "Unknown job.").into(),
                    recoverable: false,
                })?;
            artifact(db, job, kind, env)
        }
    }
}

fn model_of(env: &JobEnv<'_>, correction: bool) -> Result<String, StageError> {
    let model = if correction {
        env.config.correction_model.clone()
    } else {
        env.config.ai_model.clone()
    };
    model.filter(|m| !m.trim().is_empty()).ok_or_else(|| {
        StageError::failed(tr!(
            es: "Elige un modelo de IA en Ajustes → IA y vuelve a intentarlo.",
            en: "Choose an AI model in Settings > AI and try again."
        ))
    })
}

fn cancelled(env: &JobEnv<'_>) -> bool {
    env.cancel.load(Ordering::SeqCst)
}

// ── Transcription ────────────────────────────────────────────────────────────

fn transcribe(db: &Database, recording_id: i64, env: &JobEnv<'_>) -> Result<(), StageError> {
    let Some(ctx) = env
        .config
        .speech
        .clone()
        .filter(|speech| speech.model_available())
    else {
        return Err(StageError::failed(tr!(
            es: "Falta el modelo que convierte la voz en texto. El audio está guardado: \
             descárgalo en Ajustes > Transcripción y pulsa Reintentar.",
            en: "The speech-to-text model is missing. The audio is saved: download the model \
             in Settings > Transcription and press Retry."
        )));
    };
    let language = TranscriptionLanguage::from_code(&env.config.language)
        .unwrap_or(TranscriptionLanguage::Spanish);
    let entry = db
        .get_recording(recording_id)
        .map_err(db_error)?
        .ok_or_else(|| StageError::Failed {
            message: tr!(
                es: "La grabación ya no existe.",
                en: "The recording no longer exists."
            )
            .into(),
            recoverable: false,
        })?;
    let tracks = tracks_of_recording(db, recording_id).map_err(db_error)?;
    let voices = MeetingVoices::of_recording(db, recording_id);
    let prompt = voices.prompt(&env.config.glossary);
    let mut found: Vec<TrackSegment> = Vec::new();
    let mut legacy: Vec<crate::transcription::TranscriptSegment> = Vec::new();
    let progress = |step: usize, steps: usize, pct: i32| {
        (env.progress)(((step as i32 * 100) + pct) / steps.max(1) as i32);
    };
    if tracks.is_empty() {
        // Recordings made before dual-track capture: the single WAV, no voices.
        let wav = crate::database::recording_files(&entry.filepath)
            .into_iter()
            .find(|p| p.extension().is_some_and(|e| e == "wav"))
            .unwrap_or_else(|| PathBuf::from(&entry.filepath));
        let samples = read_wav_mono_16k(&wav).map_err(|e| {
            eprintln!("[worker] no se pudo leer el audio: {e:#}");
            StageError::Failed {
                message: tr!(
                    es: "No se pudo leer el audio de esta grabación.",
                    en: "Could not read this recording's audio."
                )
                .into(),
                recoverable: false,
            }
        })?;
        let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let input = WhisperInput { samples, peak };
        if let Some(audio) = whisper_samples(input, crate::voice_activity::detect_voice) {
            legacy = whisper(&ctx, &audio, language, prompt.as_deref(), env, &|pct| {
                progress(0, 1, pct)
            })?;
        }
    } else {
        let steps = tracks.len();
        for (i, track) in tracks.iter().enumerate() {
            let input = read_track_16k(track, env.cancel).map_err(|e| {
                eprintln!(
                    "[worker] no se pudo leer la pista {}: {e}",
                    track.track.key()
                );
                let track_name = super::voices::display_voice_name(track.track.speaker_label());
                StageError::failed(trf!(
                    es: "No se pudo leer la pista {track_name}.",
                    en: "Could not read the {track_name} track."
                ))
            })?;
            if cancelled(env) {
                return Err(StageError::Cancelled);
            }
            let Some(audio) = whisper_samples(input, crate::voice_activity::detect_voice) else {
                continue;
            };
            let segments = whisper(&ctx, &audio, language, prompt.as_deref(), env, &|pct| {
                progress(i, steps, pct)
            })?;
            found.extend(
                segments
                    .into_iter()
                    .flat_map(|s| voices.split(track.track, s)),
            );
        }
    }
    let merged = merge_segments(found);
    let speakers = voices.labels(&merged);
    let rows: Vec<NewSegment<'_>> = if tracks.is_empty() {
        legacy
            .iter()
            .map(|s| NewSegment {
                start_sec: s.start_sec,
                end_sec: s.end_sec,
                text: &s.text,
                track: None,
                speaker_label: None,
            })
            .collect()
    } else {
        merged
            .iter()
            .zip(&speakers)
            .map(|(s, label)| NewSegment {
                start_sec: s.start_sec,
                end_sec: s.end_sec,
                text: &s.text,
                track: Some(s.track.key()),
                speaker_label: Some(label.as_str()),
            })
            .collect()
    };
    db.replace_segments(recording_id, &rows).map_err(db_error)?;
    write_transcript_mirror(db, recording_id).map_err(db_error)?;
    Ok(())
}

/// What the Meet extension recorded about the people of a recording: the speaker-set
/// timeline and your own name. Recordings without them (no browser extension, older
/// recordings) and any read error give the default, i.e. today's channel labels and no
/// splitting.
#[derive(Debug, Clone, Default, PartialEq)]
struct MeetingVoices {
    timeline: Vec<crate::meeting::SpeakerEvent>,
    self_name: Option<String>,
    /// Listed participants of the meeting (Whisper vocabulary).
    participants: Vec<String>,
    /// Meeting title (Whisper vocabulary).
    title: Option<String>,
}

impl MeetingVoices {
    fn of_recording(db: &Database, recording_id: i64) -> Self {
        let timeline = crate::meeting::timeline_of_recording(db.conn(), recording_id)
            .unwrap_or_else(|e| {
                eprintln!("[worker] no se pudo leer la línea de turnos de la reunión: {e}");
                Vec::new()
            });
        let meeting = crate::meeting::meeting_of_recording(db.conn(), recording_id)
            .unwrap_or_else(|e| {
                eprintln!("[worker] no se pudo leer la reunión: {e}");
                None
            })
            .unwrap_or_default();
        MeetingVoices {
            timeline,
            self_name: meeting.self_name.filter(|n| !n.trim().is_empty()),
            participants: meeting.participants,
            title: meeting.title,
        }
    }

    /// Whisper's initial prompt: the glossary, then the meeting's names and title words
    /// (see [`vocabulary_prompt`]). Without meeting data it is the glossary alone.
    fn prompt(&self, glossary: &str) -> Option<String> {
        vocabulary_prompt(glossary, &self.vocabulary_names(), self.title.as_deref())
    }

    /// Listed participants, then your own name, then anyone heard speaking who was not
    /// listed, in that order (repeats are removed by [`vocabulary_prompt`]).
    fn vocabulary_names(&self) -> Vec<String> {
        let heard = self.timeline.iter().flat_map(|e| e.names.iter());
        self.participants
            .iter()
            .chain(self.self_name.iter())
            .chain(heard)
            .cloned()
            .collect()
    }

    /// One Whisper segment of `track` as transcript segments: system-track segments are
    /// cut where the speaker set changes (see [`crate::speaker_split`]); the microphone
    /// track, and every segment without a timeline or word times, stays whole.
    fn split(
        &self,
        track: crate::capture::TrackKind,
        segment: crate::transcription::TranscriptSegment,
    ) -> Vec<TrackSegment> {
        let whole = |s: crate::transcription::TranscriptSegment| {
            vec![TrackSegment {
                track,
                start_sec: s.start_sec,
                end_sec: s.end_sec,
                text: s.text,
            }]
        };
        if track != crate::capture::TrackKind::System || self.timeline.is_empty() {
            return whole(segment);
        }
        crate::speaker_split::split_at_speaker_changes(
            segment.start_sec,
            segment.end_sec,
            &segment.text,
            &segment.words,
            &self.timeline,
        )
        .into_iter()
        .map(|piece| TrackSegment {
            track,
            start_sec: piece.start_sec,
            end_sec: piece.end_sec,
            text: piece.text,
        })
        .collect()
    }

    /// Voice label of each segment: the speaker set that talked most during a
    /// system-track segment ("Ana", "Ana y Luis"), your name for the microphone, or the
    /// channel label ("Sistema" / "Micrófono").
    fn labels(&self, segments: &[TrackSegment]) -> Vec<String> {
        let spans: Vec<(f64, f64)> = segments.iter().map(|s| (s.start_sec, s.end_sec)).collect();
        let sets = crate::meeting::assign_speakers(&spans, &self.timeline);
        segments
            .iter()
            .zip(sets)
            .map(|(s, set)| {
                let assigned = set.map(|names| crate::meeting::speaker_set_label(&names));
                crate::meeting::speaker_label_for(
                    s.track,
                    s.track.speaker_label(),
                    assigned.as_deref(),
                    self.self_name.as_deref(),
                )
                .to_string()
            })
            .collect()
    }
}

/// Transcribes one track's speech, window by window (see [`crate::speech_regions`]): no
/// Whisper call is longer than 30 s, so a phrase invented over silence cannot be carried
/// into the next window and repeated for minutes. Times come back in track time.
fn whisper(
    speech: &Arc<dyn SpeechRecognizer>,
    audio: &WhisperAudio,
    language: TranscriptionLanguage,
    prompt: Option<&str>,
    env: &JobEnv<'_>,
    progress: &dyn Fn(i32),
) -> Result<Vec<crate::transcription::TranscriptSegment>, StageError> {
    // Whisper and the embedded AI never hold the graphics card at the same time.
    let gpu = GpuCoordinator::shared();
    let weak = Arc::downgrade(speech);
    gpu.register(
        GpuUser::Speech,
        Arc::as_ptr(speech) as *const () as usize,
        move || {
            if let Some(speech) = weak.upgrade() {
                speech.unload();
            }
        },
    );
    let _lease = gpu.acquire(GpuUser::Speech);
    let count = audio.windows.len().max(1) as i32;
    let mut segments =
        speech_regions::transcribe_windows(&audio.samples, 16_000, &audio.windows, |i, window| {
            if cancelled(env) {
                return Err(StageError::Cancelled);
            }
            let base = i as i32 * 100;
            whisper_window(speech, window, language, prompt, env, &|pct| {
                progress((base + pct) / count)
            })
        })?;
    snap_starts_to_speech(&mut segments, &audio.samples, 16_000);
    Ok(segments)
}

/// One Whisper call on at most 30 s of packed speech.
fn whisper_window(
    speech: &Arc<dyn SpeechRecognizer>,
    samples: &[f32],
    language: TranscriptionLanguage,
    prompt: Option<&str>,
    env: &JobEnv<'_>,
    progress: &dyn Fn(i32),
) -> Result<Vec<crate::transcription::TranscriptSegment>, StageError> {
    // Whisper reports progress from its own thread: relay it through a channel.
    let (tx, rx) = mpsc::channel::<i32>();
    let cancel = Arc::new(AtomicBool::new(cancelled(env)));
    let result = std::thread::scope(|scope| {
        let flag = cancel.clone();
        let handle = scope.spawn(move || {
            speech.transcribe(SpeechJob {
                audio: samples,
                language,
                prompt,
                progress: Box::new(move |pct| {
                    let _ = tx.send(pct);
                }),
                cancel: Some(flag),
            })
        });
        while !handle.is_finished() {
            if let Ok(pct) = rx.recv_timeout(Duration::from_millis(200)) {
                progress(pct);
            }
            if cancelled(env) {
                cancel.store(true, Ordering::SeqCst);
            }
        }
        handle.join()
    });
    if cancelled(env) {
        return Err(StageError::Cancelled);
    }
    match result {
        Ok(Ok(segments)) => Ok(segments),
        Ok(Err(e)) => {
            eprintln!("[worker] Whisper falló: {e:#}");
            Err(StageError::failed(speech_failed()))
        }
        Err(_) => Err(StageError::failed(speech_failed())),
    }
}

fn speech_failed() -> &'static str {
    tr!(es: "No se pudo convertir la voz en texto.", en: "Could not turn speech into text.")
}

/// A track ready for Whisper: its prepared samples and the windows of speech to send.
#[derive(Debug, Clone, PartialEq)]
pub struct WhisperAudio {
    pub samples: Vec<f32>,
    pub windows: Vec<Window>,
}

/// What Whisper gets from a track: nothing for a silent track (judged on the raw peak),
/// otherwise the samples with rumble removed and the speech brought to the target level,
/// and the windows holding its speech. The speech is found on the raw samples: after the
/// gain, a near-silent stretch looks like speech and Whisper invents text for it.
///
/// `detect_voice` gets the raw samples and returns where a voice is heard (`None` when
/// the VAD is unavailable, which keeps every energy region); see
/// [`crate::voice_activity::detect_voice`]. It only runs on tracks that are not silent.
pub fn whisper_samples(
    input: WhisperInput,
    detect_voice: impl FnOnce(&[f32]) -> Option<Vec<std::ops::Range<usize>>>,
) -> Option<WhisperAudio> {
    if input.peak < SILENT_TRACK_PEAK || input.samples.is_empty() {
        return None;
    }
    let voice = detect_voice(&input.samples);
    let windows = speech_regions::plan_windows(&input.samples, 16_000, voice.as_deref());
    if windows.is_empty() {
        return None;
    }
    let mut samples = input.samples;
    prepare_for_whisper(&mut samples, 16_000);
    Some(WhisperAudio { samples, windows })
}

/// Reads any PCM WAV as 16 kHz mono (linear resampling; legacy single-file recordings).
pub fn read_wav_mono_16k(path: &Path) -> anyhow::Result<Vec<f32>> {
    // i18n-ignore (only logged)
    let mut reader = hound::WavReader::open(path).context("abrir WAV")?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels.max(1));
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample.saturating_sub(1))) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<_, _>>()?
        }
    };
    let mono: Vec<f32> = raw
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect();
    Ok(resample_linear(&mono, spec.sample_rate, 16_000))
}

fn resample_linear(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 {
        return input.to_vec();
    }
    let ratio = f64::from(from) / f64::from(to);
    let len = (input.len() as f64 / ratio) as usize;
    (0..len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let index = pos as usize;
            let frac = (pos - index as f64) as f32;
            let a = input[index.min(input.len() - 1)];
            let b = input[(index + 1).min(input.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

// ── Text for the model ───────────────────────────────────────────────────────

/// The transcript as the model sees it (display text and voice names).
pub fn source_segments(segments: &[TranscriptSegment], names: &VoiceNames) -> Vec<SourceSegment> {
    segments
        .iter()
        .filter(|s| !s.display_text().trim().is_empty())
        .map(|s| SourceSegment {
            id: s.id,
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            speaker: names.of_segment(s).map(str::to_string),
            text: s.display_text().trim().to_string(),
            marks: Vec::new(),
        })
        .collect()
}

/// What the model reads next to the transcript besides the words: the moments the
/// person marked and the chapters of screen sharing, as `(seconds, note)` (see
/// [`crate::notebook::extract::attach_marks`]). Read errors give no notes: they are a
/// bonus, never a reason to fail.
fn timeline_notes(db: &Database, recording_id: i64) -> Vec<(f64, String)> {
    let moments = crate::moments::of_recording(db.conn(), recording_id).unwrap_or_else(|e| {
        eprintln!("[worker] no se pudieron leer los momentos marcados: {e}");
        Vec::new()
    });
    let events = crate::meeting::presentation_events_of_recording(db.conn(), recording_id)
        .unwrap_or_else(|e| {
            eprintln!("[worker] no se pudieron leer las presentaciones: {e}");
            Vec::new()
        });
    let until = db
        .get_recording(recording_id)
        .ok()
        .flatten()
        .map_or(0.0, |r| r.duration_secs);
    let chapters = crate::chapters::chapters(&events, until);
    chapter_and_moment_notes(&moments, &chapters)
}

/// Notes of [`timeline_notes`] in time order (chapters before moments at the same time).
pub fn chapter_and_moment_notes(
    moments: &[crate::moments::Moment],
    chapters: &[crate::chapters::Chapter],
) -> Vec<(f64, String)> {
    let mut notes: Vec<(f64, String)> = chapters
        .iter()
        .map(|c| (c.start_sec, crate::chapters::ai_note(c)))
        .chain(
            moments
                .iter()
                .map(|m| (m.offset_sec, crate::moments::ai_note(m))),
        )
        .collect();
    notes.sort_by(|a, b| a.0.total_cmp(&b.0));
    notes
}

fn load_source(db: &Database, recording_id: i64) -> Result<Vec<SourceSegment>, StageError> {
    let segments = db
        .get_segments_by_recording(recording_id)
        .map_err(db_error)?;
    let names = voices::load(db.conn(), recording_id).map_err(db_error)?;
    let mut source = source_segments(&segments, &names);
    crate::notebook::extract::attach_marks(&mut source, &timeline_notes(db, recording_id));
    Ok(source)
}

/// Hash of what the model would read (text, voices) plus the job parameters.
pub fn input_hash(source: &[SourceSegment], kind: &str, model: &str, version: i64) -> String {
    let mut parts: Vec<String> = vec![kind.to_string(), model.to_string(), version.to_string()];
    for s in source {
        let mut part = format!("{}|{}|{}", s.id, s.speaker.as_deref().unwrap_or(""), s.text);
        // Marks change what the model reads; without them the hash is what it always was.
        if !s.marks.is_empty() {
            part.push_str(&format!("|{}", s.marks.join("\u{1f}")));
        }
        parts.push(part);
    }
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    stable_hash(&refs)
}

/// Rewrites the `.txt` next to the audio from the segments (what "Abrir la
/// transcripción" opens and older tools read).
pub fn write_transcript_mirror(db: &Database, recording_id: i64) -> rusqlite::Result<()> {
    let Some(entry) = db.get_recording(recording_id)? else {
        return Ok(());
    };
    let segments = db.get_segments_by_recording(recording_id)?;
    if segments.is_empty() || !entry.filepath.ends_with(".txt") {
        return Ok(());
    }
    let names = voices::load(db.conn(), recording_id)?;
    let text = segments
        .iter()
        .map(|s| match names.label_of_segment(s) {
            Some(voice) => format!(
                "[{}] {}: {}",
                format_offset(s.start_sec),
                voice,
                s.display_text().trim()
            ),
            None => format!(
                "[{}] {}",
                format_offset(s.start_sec),
                s.display_text().trim()
            ),
        })
        .collect::<Vec<_>>()
        .join("\n");
    if let Err(e) = std::fs::write(&entry.filepath, text) {
        eprintln!("[worker] no se pudo actualizar el archivo de texto: {e}");
    }
    Ok(())
}

// ── AI stages ────────────────────────────────────────────────────────────────

fn backend<'a>(env: &JobEnv<'a>) -> Result<&'a dyn TextGenerator, StageError> {
    env.backend
        .clone()
        .map_err(|e| StageError::failed(e.to_string()))
}

fn run_context<'a>(
    env: &JobEnv<'a>,
    backend: &'a dyn TextGenerator,
    model: &'a str,
    progress: &'a dyn Fn(usize, usize),
    cancel: &'a dyn Fn() -> bool,
) -> RunContext<'a> {
    RunContext {
        backend,
        model,
        cancel,
        progress,
        prompt: None,
        vars: &[],
        context_tokens: env.config.context_tokens,
    }
}

/// Spanish name of the language the AI writes this recording's notes in (its own
/// language when known, else the transcription language, else the interface language).
fn notes_language_name(db: &Database, recording_id: i64, env: &JobEnv<'_>) -> String {
    let recorded = db
        .get_recording(recording_id)
        .ok()
        .flatten()
        .and_then(|e| e.language);
    let code = super::prompts::notes_language(
        recorded.as_deref(),
        &env.config.language,
        crate::i18n::lang(),
    );
    super::prompts::language_name(&code).to_string()
}

fn correct(db: &Database, recording_id: i64, env: &JobEnv<'_>) -> Result<(), StageError> {
    let model = model_of(env, true)?;
    let backend = backend(env)?;
    let source = load_source(db, recording_id)?;
    if source.is_empty() {
        return Ok(());
    }
    let progress = |done: usize, total: usize| (env.progress)((done * 100 / total.max(1)) as i32);
    let cancel = || cancelled(env);
    let ctx = run_context(env, backend, &model, &progress, &cancel);
    let fixes = extract::correct_segments(&ctx, &source)?;
    db.apply_corrections(recording_id, &fixes)
        .map_err(db_error)?;
    write_transcript_mirror(db, recording_id).map_err(db_error)?;
    Ok(())
}

fn title(db: &Database, recording_id: i64, env: &JobEnv<'_>) -> Result<(), StageError> {
    let model = model_of(env, false)?;
    let backend = backend(env)?;
    let source = load_source(db, recording_id)?;
    if source.is_empty() {
        return Ok(());
    }
    let progress = |_: usize, _: usize| {};
    let cancel = || cancelled(env);
    let language = notes_language_name(db, recording_id, env);
    let vars = [("idioma", language.as_str())];
    let ctx = RunContext {
        vars: &vars,
        ..run_context(env, backend, &model, &progress, &cancel)
    };
    if let Some(tt) = extract::title_and_tags(&ctx, &source)? {
        let tags = tt.tags.join(", ");
        db.set_generated_title_and_tags(recording_id, Some(&tt.title), Some(&tags))
            .map_err(db_error)?;
    }
    Ok(())
}

fn artifact(
    db: &Database,
    job: &JobRow,
    kind: ArtifactKind,
    env: &JobEnv<'_>,
) -> Result<(), StageError> {
    // Resuming after a crash: the result may already be stored.
    if artifacts::by_job(db.conn(), job.id)
        .map_err(db_error)?
        .is_some()
    {
        return Ok(());
    }
    let model = model_of(env, false)?;
    let backend = backend(env)?;
    let revision = db.transcript_revision(job.recording_id).map_err(db_error)?;
    let source = load_source(db, job.recording_id)?;
    let progress = |done: usize, total: usize| (env.progress)((done * 100 / total.max(1)) as i32);
    let cancel = || cancelled(env);
    let prompt: PromptText = env.config.prompts.current(kind);
    let title = db
        .get_recording(job.recording_id)
        .map_err(db_error)?
        .and_then(|e| e.title)
        .unwrap_or_default();
    let language = notes_language_name(db, job.recording_id, env);
    let vars = [("titulo", title.as_str()), ("idioma", language.as_str())];
    let ctx = RunContext {
        prompt: Some(&prompt),
        vars: &vars,
        ..run_context(env, backend, &model, &progress, &cancel)
    };
    let outcome = extract::extract_kind(kind, &ctx, &source)?;
    artifacts::insert(
        db.conn(),
        &NewArtifact {
            recording_id: Some(job.recording_id),
            project: None,
            kind,
            json: &outcome.json,
            valid: outcome.valid,
            issues: &outcome.issues,
            warnings: &outcome.warnings,
            model: &model,
            template_version: env.config.prompts.version(kind),
            transcript_revision: revision,
            job_id: Some(job.id),
        },
    )
    .map_err(db_error)?;
    db.mark_recording_has_summaries(job.recording_id)
        .map_err(db_error)?;
    Ok(())
}

/// After the text exists (or was corrected), queue the next automatic stages.
fn chain_after_text(
    db: &Database,
    recording_id: i64,
    config: &WorkerConfig,
    after_transcription: bool,
) -> Result<(), StageError> {
    let source = load_source(db, recording_id)?;
    if source.is_empty() {
        return Ok(());
    }
    if after_transcription {
        if let Some(model) = config.correction_model.as_deref().filter(|m| !m.is_empty()) {
            let hash = input_hash(&source, "correct", model, jobs::PIPELINE_VERSION);
            jobs::enqueue(db.conn(), recording_id, Stage::Correct, None, &hash)
                .map_err(db_error)?;
            return Ok(());
        }
    }
    let Some(model) = config.ai_model.as_deref().filter(|m| !m.is_empty()) else {
        return Ok(());
    };
    let hash = input_hash(&source, "title", model, jobs::PIPELINE_VERSION);
    jobs::enqueue(
        db.conn(),
        recording_id,
        Stage::Summarize,
        Some("title"),
        &hash,
    )
    .map_err(db_error)?;
    for kind in config.auto_kinds() {
        let version = config.prompts.version(kind);
        enqueue_artifact_with(db, recording_id, kind, model, version, &source).map_err(db_error)?;
    }
    Ok(())
}

/// Stage a kind of result belongs to.
pub fn stage_of(kind: ArtifactKind) -> Stage {
    match kind {
        ArtifactKind::Executive | ArtifactKind::Complete => Stage::Summarize,
        _ => Stage::Extract,
    }
}

fn enqueue_artifact_with(
    db: &Database,
    recording_id: i64,
    kind: ArtifactKind,
    model: &str,
    version: i64,
    source: &[SourceSegment],
) -> rusqlite::Result<(i64, bool)> {
    let hash = input_hash(source, kind.key(), model, version);
    jobs::enqueue(
        db.conn(),
        recording_id,
        stage_of(kind),
        Some(kind.key()),
        &hash,
    )
}

/// What a request from the UI did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requested {
    Queued,
    AlreadyRunning,
    /// Same text, same model, already done: a new version would be identical.
    UpToDate,
}

/// "Crear" / "Regenerar" / "Reintentar" for one kind with the original prompts.
pub fn request_artifact(
    db: &Database,
    recording_id: i64,
    kind: ArtifactKind,
    model: &str,
) -> rusqlite::Result<Requested> {
    request_artifact_version(db, recording_id, kind, model, kind.template_version())
}

/// [`request_artifact`] for the current template `version` of the kind (a new prompt
/// version makes a new job even when the text did not change).
pub fn request_artifact_version(
    db: &Database,
    recording_id: i64,
    kind: ArtifactKind,
    model: &str,
    version: i64,
) -> rusqlite::Result<Requested> {
    let source = load_source(db, recording_id).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let (id, created) = enqueue_artifact_with(db, recording_id, kind, model, version, &source)?;
    if created {
        return Ok(Requested::Queued);
    }
    let Some(job) = jobs::get(db.conn(), id)? else {
        return Ok(Requested::Queued);
    };
    Ok(match job.status {
        s if s.is_active() => Requested::AlreadyRunning,
        jobs::JobStatus::Done => {
            // A done job whose result is an invalid draft may be asked again.
            let invalid =
                artifacts::latest(db.conn(), recording_id, kind)?.is_some_and(|a| !a.valid);
            if invalid {
                let hash = format!("{}+{}", job.input_hash, job.attempts + chrono_nonce());
                jobs::enqueue(
                    db.conn(),
                    recording_id,
                    stage_of(kind),
                    Some(kind.key()),
                    &hash,
                )?;
                Requested::Queued
            } else {
                Requested::UpToDate
            }
        }
        _ => {
            jobs::apply(db.conn(), id, JobEvent::Retry)?;
            Requested::Queued
        }
    })
}

fn chrono_nonce() -> i64 {
    chrono::Local::now().timestamp()
}

/// "Transcribir ahora" / "Reintentar" for the text of a recording.
pub fn request_transcription(db: &Database, recording_id: i64) -> rusqlite::Result<Requested> {
    let parts = db.list_track_parts_for_recording(recording_id)?;
    let identity: Vec<String> = if parts.is_empty() {
        db.get_recording(recording_id)?
            .map(|e| vec![e.filepath])
            .unwrap_or_default()
    } else {
        parts
            .iter()
            .map(|p| format!("{}|{}|{}", p.path, p.start_sample, p.length))
            .collect()
    };
    let refs: Vec<&str> = identity.iter().map(String::as_str).collect();
    let hash = stable_hash(&refs);
    let (id, created) = jobs::enqueue(db.conn(), recording_id, Stage::Transcribe, None, &hash)?;
    if created {
        return Ok(Requested::Queued);
    }
    match jobs::get(db.conn(), id)?.map(|j| j.status) {
        Some(s) if s.is_active() => Ok(Requested::AlreadyRunning),
        Some(jobs::JobStatus::Done) => {
            // Explicit re-transcription of the same audio (e.g. after changing model).
            let again = format!("{hash}+{}", chrono_nonce());
            jobs::enqueue(db.conn(), recording_id, Stage::Transcribe, None, &again)?;
            Ok(Requested::Queued)
        }
        _ => {
            jobs::apply(db.conn(), id, JobEvent::Retry)?;
            Ok(Requested::Queued)
        }
    }
}

/// Retries a failed or cancelled job.
pub fn retry_job(db: &Database, job_id: i64) -> rusqlite::Result<bool> {
    Ok(jobs::apply(db.conn(), job_id, JobEvent::Retry)?.is_some())
}

// ── Consent prompts for remote providers ─────────────────────────────────────

/// A request waiting for the person's answer.
pub struct PendingConsent {
    pub preview: OutboundPreview,
    answer: mpsc::Sender<bool>,
}

impl PendingConsent {
    pub fn answer(self, approved: bool) {
        let _ = self.answer.send(approved);
    }
}

type Notify = Box<dyn Fn() + Send + Sync>;

/// Consent gate answered by the UI: the requesting thread waits until the dialog is
/// answered (or the app quits).
#[derive(Clone, Default)]
pub struct PromptGate {
    pending: Arc<Mutex<Vec<PendingConsent>>>,
    notify: Arc<Mutex<Option<Notify>>>,
    /// Destinations the person chose to send to without asking (Ajustes → IA revokes).
    always: Arc<Mutex<Vec<String>>>,
}

impl PromptGate {
    /// Replaces the destinations allowed without asking (from the saved settings).
    pub fn set_always(&self, providers: impl IntoIterator<Item = String>) {
        if let Ok(mut always) = self.always.lock() {
            *always = providers.into_iter().collect();
        }
    }

    fn allowed_always(&self, provider: &str) -> bool {
        self.always
            .lock()
            .is_ok_and(|always| always.iter().any(|p| p == provider))
    }

    pub fn set_notify(&self, notify: Box<dyn Fn() + Send + Sync>) {
        if let Ok(mut n) = self.notify.lock() {
            *n = Some(notify);
        }
    }

    /// The oldest request waiting for an answer, if any.
    pub fn take_pending(&self) -> Option<PendingConsent> {
        let mut pending = self.pending.lock().ok()?;
        (!pending.is_empty()).then(|| pending.remove(0))
    }

    pub fn has_pending(&self) -> bool {
        self.pending.lock().is_ok_and(|p| !p.is_empty())
    }
}

impl ConsentGate for PromptGate {
    fn approve(&self, preview: &OutboundPreview) -> bool {
        if self.allowed_always(&preview.provider) {
            return true;
        }
        let (tx, rx) = mpsc::channel();
        match self.pending.lock() {
            Ok(mut pending) => pending.push(PendingConsent {
                preview: preview.clone(),
                answer: tx,
            }),
            Err(_) => return false,
        }
        if let Ok(notify) = self.notify.lock() {
            if let Some(notify) = notify.as_ref() {
                notify();
            }
        }
        rx.recv().unwrap_or(false)
    }
}

/// Recordings whose jobs are queued or running, and the newest failure of each stage.
pub fn job_overview(
    db: &Database,
    recording_id: i64,
) -> rusqlite::Result<HashMap<(Stage, Option<String>), JobRow>> {
    let mut map = HashMap::new();
    for job in jobs::jobs_for_recording(db.conn(), recording_id)? {
        map.insert((job.stage, job.kind.clone()), job);
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(provider: &str) -> OutboundPreview {
        OutboundPreview {
            provider: provider.to_string(),
            model: "m".to_string(),
            text: "t".to_string(),
        }
    }

    #[test]
    fn a_provider_allowed_always_is_not_asked_again_until_revoked() {
        let gate = PromptGate::default();
        gate.set_always(["ChatGPT (api.openai.com)".to_string()]);
        assert!(gate.approve(&preview("ChatGPT (api.openai.com)")));
        assert!(!gate.has_pending(), "no dialog for an allowed provider");
        // Another destination still asks.
        let asking = gate.clone();
        let other =
            std::thread::spawn(move || asking.approve(&preview("https://openrouter.ai/api/v1")));
        let pending = loop {
            if let Some(p) = gate.take_pending() {
                break p;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(pending.preview.provider, "https://openrouter.ai/api/v1");
        pending.answer(false);
        assert!(!other.join().expect("join"));
        // Revoked: it asks again.
        gate.set_always(Vec::<String>::new());
        let asking = gate.clone();
        let again =
            std::thread::spawn(move || asking.approve(&preview("ChatGPT (api.openai.com)")));
        let pending = loop {
            if let Some(p) = gate.take_pending() {
                break p;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        pending.answer(true);
        assert!(again.join().expect("join"));
    }
    use crate::database::NewRecording;

    #[test]
    fn whisper_gets_quiet_speech_at_the_target_level_and_skips_silent_tracks() {
        use crate::capture::level::{amplitude_to_dbfs, peak_and_rms};
        use crate::capture::loudness::TARGET_DBFS;
        // The user's microphone: speech around −44 dBFS RMS.
        let amp = 10f32.powf(-44.0 / 20.0) * std::f32::consts::SQRT_2;
        let quiet: Vec<f32> = (0..48_000)
            .map(|i| amp * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 16_000.0).sin())
            .collect();
        let peak = quiet.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let audio = whisper_samples(
            WhisperInput {
                samples: quiet,
                peak,
            },
            |_| None,
        )
        .expect("speech is transcribed");
        let (_, rms) = peak_and_rms(&audio.samples[16_000..]);
        assert!((amplitude_to_dbfs(rms) - TARGET_DBFS).abs() < 1.0);
        assert_eq!(
            whisper_samples(
                WhisperInput {
                    samples: vec![0.001; 16_000],
                    peak: 0.001,
                },
                |_| None
            ),
            None
        );
    }
    #[test]
    fn whisper_only_gets_the_speech_of_a_track_in_short_windows() {
        // 10 s of speech, 3 minutes of near silence (another person talking on the other
        // track), 10 s of speech: the silence used to be sent too, and Whisper invented a
        // phrase there and repeated it for minutes.
        let speech = |secs: usize| -> Vec<f32> {
            let amp = 10f32.powf(-30.0 / 20.0) * std::f32::consts::SQRT_2;
            (0..secs * 16_000)
                .map(|i| amp * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 16_000.0).sin())
                .collect()
        };
        let mut samples = speech(10);
        samples.extend(vec![0.000_05; 180 * 16_000]);
        samples.extend(speech(10));
        let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let audio = whisper_samples(WhisperInput { samples, peak }, |_| None).expect("speech");
        assert_eq!(audio.windows.len(), 1, "both bursts fit in one window");
        let window = &audio.windows[0];
        assert!(window.len <= 30 * 16_000);
        assert_eq!(window.pieces.len(), 2);
        assert!(window.pieces[1].source.start >= 189 * 16_000);
    }
    #[test]
    #[allow(clippy::single_range_in_vec_init)] // voice spans
    fn the_voice_gate_decides_which_regions_reach_whisper() {
        let amp = 10f32.powf(-30.0 / 20.0) * std::f32::consts::SQRT_2;
        let tone = || -> Vec<f32> {
            (0..2 * 16_000)
                .map(|i| amp * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / 16_000.0).sin())
                .collect()
        };
        let mut samples = tone();
        samples.extend(vec![0.000_05; 5 * 16_000]);
        samples.extend(tone());
        let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let input = || WhisperInput {
            samples: samples.clone(),
            peak,
        };
        // No voice anywhere (a join chime): nothing goes to Whisper.
        assert_eq!(whisper_samples(input(), |_| Some(Vec::new())), None);
        // VAD unavailable: every energy region, as before.
        let ungated = whisper_samples(input(), |_| None).expect("ungated");
        assert_eq!(ungated.windows[0].pieces.len(), 2);
        // Voice in the second burst only.
        let gated = whisper_samples(input(), |raw| {
            assert_eq!(raw.len(), samples.len(), "the VAD hears the raw track");
            Some(vec![8 * 16_000..8 * 16_000 + 8_000])
        })
        .expect("voiced");
        assert_eq!(gated.windows[0].pieces.len(), 1);
        assert!(gated.windows[0].pieces[0].source.start >= 6 * 16_000);
        // A silent track never runs the VAD.
        let silent = WhisperInput {
            samples: vec![0.0; 16_000],
            peak: 0.0,
        };
        assert_eq!(
            whisper_samples(silent, |_| panic!("VAD on a silent track")),
            None
        );
    }
    use crate::notebook::llm::ScriptedBackend;
    use crate::notebook::model::Tasks;

    fn setup() -> (tempfile::TempDir, Database, i64) {
        let dir = tempfile::tempdir().expect("tempdir");
        let txt = dir.path().join("grabacion_1.txt");
        std::fs::write(&txt, "").expect("txt");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        let id = db
            .insert_recording(NewRecording {
                filename: "grabacion_1.txt",
                filepath: &txt.to_string_lossy(),
                created_at: "2026-10-20 10:00:00",
                duration_secs: 60.0,
                ollama_used: false,
                ollama_model: None,
                title: None,
                tags: None,
            })
            .expect("recording");
        db.replace_segments(
            id,
            &[
                NewSegment {
                    start_sec: 0.0,
                    end_sec: 3.0,
                    text: "Podríamos publicarlo el viernes.",
                    track: Some("system"),
                    speaker_label: Some("Sistema"),
                },
                NewSegment {
                    start_sec: 3.0,
                    end_sec: 6.0,
                    text: "Acordamos publicar el viernes y Laura prepara la etiqueta.",
                    track: Some("system"),
                    speaker_label: Some("Sistema"),
                },
                NewSegment {
                    start_sec: 6.0,
                    end_sec: 9.0,
                    text: "yo me encargo de las notas",
                    track: Some("mic"),
                    speaker_label: Some("Micrófono"),
                },
            ],
        )
        .expect("segments");
        (dir, db, id)
    }

    fn config(db_path: PathBuf) -> WorkerConfig {
        WorkerConfig {
            db_path,
            ai_model: Some("qwen3.5:2b".into()),
            ollama_host: "localhost".into(),
            ollama_port: 11434,
            ..WorkerConfig::default()
        }
    }

    fn env<'a>(
        config: &'a WorkerConfig,
        backend: &'a ScriptedBackend,
        cancel: &'a AtomicBool,
    ) -> JobEnv<'a> {
        JobEnv {
            config,
            backend: Ok(backend),
            cancel,
            progress: &|_| {},
        }
    }

    #[test]
    fn extraction_jobs_store_versions_once_even_when_resumed() {
        let (dir, db, rid) = setup();
        let cfg = config(dir.path().join("r.db"));
        let ids = db.get_segments_by_recording(rid).expect("segments");
        let reply = format!(
            r#"{{"tasks":[{{"title":"Preparar la etiqueta","owner":"Laura","due_text":"el viernes","segment_ids":[{}],"quote":"Laura prepara la etiqueta"}}]}}"#,
            ids[1].id
        );
        let backend = ScriptedBackend::ok(&[&reply]);
        let cancel = AtomicBool::new(false);
        assert_eq!(
            request_artifact(&db, rid, ArtifactKind::Tasks, "qwen3.5:2b").expect("req"),
            Requested::Queued
        );
        let job = jobs::claim_next(db.conn()).expect("claim").expect("job");
        run_job(&db, &job, &env(&cfg, &backend, &cancel)).expect("runs");
        // Resumed after a crash before "done" was written: nothing is sent again.
        run_job(&db, &job, &env(&cfg, &backend, &cancel)).expect("idempotent");
        assert_eq!(backend.requests().len(), 1);
        let stored = artifacts::latest(db.conn(), rid, ArtifactKind::Tasks)
            .expect("q")
            .expect("row");
        assert!(stored.valid);
        let tasks: Tasks = serde_json::from_value(stored.json).expect("tasks");
        assert_eq!(
            tasks.tasks[0].due_text, None,
            "the date was for the publication"
        );
        jobs::apply(db.conn(), job.id, JobEvent::Succeed).expect("done");
        assert_eq!(
            request_artifact(&db, rid, ArtifactKind::Tasks, "qwen3.5:2b").expect("req"),
            Requested::UpToDate
        );
        // Editing the text makes a new request possible (new input).
        db.update_segment_text(ids[2].id, Some("Yo me encargo de las notas."))
            .expect("edit");
        assert_eq!(
            request_artifact(&db, rid, ArtifactKind::Tasks, "qwen3.5:2b").expect("req"),
            Requested::Queued
        );
    }

    #[test]
    fn marked_moments_and_chapters_reach_the_model_next_to_their_text() {
        let (_dir, db, rid) = setup();
        let plain = load_source(&db, rid).expect("source");
        assert!(
            plain.iter().all(|s| s.marks.is_empty()),
            "no marks, no change"
        );
        let before = input_hash(&plain, "tasks", "m", 1);
        db.insert_recording_session("s-m", "/r/s").expect("session");
        db.link_session_to_recording("s-m", rid).expect("link");
        crate::moments::insert_for_session(
            db.conn(),
            "s-m",
            4.0,
            crate::moments::MomentKind::Decision,
            crate::moments::MomentSource::Meet,
        )
        .expect("moment");
        crate::meeting::insert_presentation_event(db.conn(), "s-m", 1.0, true, Some("Ana"))
            .expect("start");
        crate::meeting::insert_presentation_event(db.conn(), "s-m", 5.0, false, None)
            .expect("stop");
        let source = load_source(&db, rid).expect("source");
        assert_eq!(
            source[0].marks,
            vec!["[00:01–00:05] Ana presenta su pantalla".to_string()]
        );
        assert_eq!(
            source[1].marks,
            vec!["[00:04 · decisión] marcado por la persona".to_string()]
        );
        assert_ne!(input_hash(&source, "tasks", "m", 1), before);
    }

    #[test]
    fn corrections_update_segments_and_chain_the_ai_stages() {
        let (dir, db, rid) = setup();
        let mut cfg = config(dir.path().join("r.db"));
        cfg.correction_model = Some("qwen3.5:2b".into());
        let ids = db.get_segments_by_recording(rid).expect("segments");
        let reply = format!(
            r#"{{"segments":[{{"id":{},"text":"Yo me encargo de las notas."}}]}}"#,
            ids[2].id
        );
        let backend = ScriptedBackend::ok(&[&reply]);
        let cancel = AtomicBool::new(false);
        let source = load_source(&db, rid).expect("source");
        jobs::enqueue(
            db.conn(),
            rid,
            Stage::Correct,
            None,
            &input_hash(&source, "correct", "m", 1),
        )
        .expect("q");
        let job = jobs::claim_next(db.conn()).expect("claim").expect("job");
        run_job(&db, &job, &env(&cfg, &backend, &cancel)).expect("runs");
        let segments = db.get_segments_by_recording(rid).expect("segments");
        assert_eq!(segments[2].display_text(), "Yo me encargo de las notas.");
        assert!(segments[2].is_ai_corrected());
        assert_eq!(
            segments[2].text, "yo me encargo de las notas",
            "Whisper text kept"
        );
        let queued: Vec<(Stage, Option<String>)> = jobs::jobs_for_recording(db.conn(), rid)
            .expect("jobs")
            .into_iter()
            .filter(|j| j.status == jobs::JobStatus::Queued)
            .map(|j| (j.stage, j.kind))
            .collect();
        assert_eq!(
            queued.len(),
            4,
            "title + executive + tasks + decisions: {queued:?}"
        );
        let mirror = std::fs::read_to_string(dir.path().join("grabacion_1.txt")).expect("txt");
        assert!(mirror.contains("[00:06] Micrófono: Yo me encargo de las notas."));
    }

    #[test]
    fn the_chosen_automatic_results_are_queued_and_none_when_manual() {
        let (dir, db, rid) = setup();
        let mut cfg = config(dir.path().join("r.db"));
        cfg.auto_kinds = Some(vec![ArtifactKind::Complete]);
        chain_after_text(&db, rid, &cfg, false).expect("chain");
        let kinds = |db: &Database| -> Vec<Option<String>> {
            jobs::jobs_for_recording(db.conn(), rid)
                .expect("jobs")
                .into_iter()
                .map(|j| j.kind)
                .collect()
        };
        assert_eq!(
            kinds(&db),
            vec![Some("title".into()), Some("complete".into())]
        );
        assert_eq!(kinds_of(&db, rid), kinds(&db));

        let (dir2, db2, rid2) = setup();
        let mut manual = config(dir2.path().join("r.db"));
        manual.auto_kinds = Some(vec![]);
        chain_after_text(&db2, rid2, &manual, false).expect("chain");
        assert_eq!(kinds_of(&db2, rid2), vec![Some("title".to_string())]);
    }

    fn kinds_of(db: &Database, rid: i64) -> Vec<Option<String>> {
        jobs::jobs_for_recording(db.conn(), rid)
            .expect("jobs")
            .into_iter()
            .map(|j| j.kind)
            .collect()
    }

    #[test]
    fn edited_prompts_are_sent_and_their_version_is_stored() {
        let (dir, db, rid) = setup();
        let mut cfg = config(dir.path().join("r.db"));
        let mut store = PromptStore::default();
        store
            .commit(
                ArtifactKind::Tasks,
                PromptText {
                    system: "Solo tareas con responsable. Idioma: {idioma}.".into(),
                    user: "Datos:\n{fragmentos}".into(),
                },
                "d",
            )
            .expect("valid");
        cfg.prompts = Arc::new(store);
        cfg.language = "es".into();
        let backend = ScriptedBackend::ok(&[r#"{"tasks":[]}"#]);
        let cancel = AtomicBool::new(false);
        assert_eq!(
            request_artifact_version(&db, rid, ArtifactKind::Tasks, "qwen3.5:2b", 2).expect("req"),
            Requested::Queued
        );
        let job = jobs::claim_next(db.conn()).expect("claim").expect("job");
        run_job(&db, &job, &env(&cfg, &backend, &cancel)).expect("runs");
        let sent = backend.requests();
        assert!(sent[0]
            .system
            .starts_with("Solo tareas con responsable. Idioma: español."));
        assert!(
            sent[0]
                .system
                .ends_with(&super::super::prompts::language_rule("español")),
            "the notes language rule comes last"
        );
        assert!(sent[0].user.starts_with("Datos:\n{\"fragmentos\""));
        let stored = artifacts::latest(db.conn(), rid, ArtifactKind::Tasks)
            .expect("q")
            .expect("row");
        assert_eq!(stored.template_version, 2);
        // The same text with the original prompt is a different job.
        assert_eq!(
            request_artifact(&db, rid, ArtifactKind::Tasks, "qwen3.5:2b").expect("req"),
            Requested::Queued
        );
    }

    #[test]
    fn a_title_typed_by_the_user_is_never_replaced() {
        let (dir, db, rid) = setup();
        let cfg = config(dir.path().join("r.db"));
        let cancel = AtomicBool::new(false);
        let reply = r#"{"title":"Lanzamiento de la versión","tags":["lanzamiento","etiqueta"]}"#;
        let (id, _) =
            jobs::enqueue(db.conn(), rid, Stage::Summarize, Some("title"), "h").expect("q");
        let job = jobs::get(db.conn(), id).expect("get").expect("row");
        // The user renames the recording while the job runs.
        db.update_recording_title(rid, Some("Mi reunión"))
            .expect("rename");
        run_job(
            &db,
            &job,
            &env(&cfg, &ScriptedBackend::ok(&[reply]), &cancel),
        )
        .expect("runs");
        let entry = db.get_recording(rid).expect("q").expect("row");
        assert_eq!(entry.title.as_deref(), Some("Mi reunión"));
        assert_eq!(
            entry.tags.as_deref(),
            Some("lanzamiento, etiqueta"),
            "tags still added"
        );
        // Without a user title the generated one is used, and may be refreshed later.
        db.update_recording_title(rid, None).expect("clear");
        run_job(
            &db,
            &job,
            &env(&cfg, &ScriptedBackend::ok(&[reply]), &cancel),
        )
        .expect("runs");
        let entry = db.get_recording(rid).expect("q").expect("row");
        assert_eq!(entry.title.as_deref(), Some("Lanzamiento de la versión"));
        assert_eq!(entry.title_source.as_deref(), Some("auto"));
    }

    #[test]
    fn failures_are_recoverable_and_nothing_is_resent_automatically() {
        let (dir, db, rid) = setup();
        let cfg = config(dir.path().join("r.db"));
        let cancel = AtomicBool::new(false);
        let backend = ScriptedBackend::new([Err(LlmError::Unreachable)]);
        request_artifact(&db, rid, ArtifactKind::Decisions, "qwen3.5:2b").expect("req");
        let job = jobs::claim_next(db.conn()).expect("claim").expect("job");
        let err = run_job(&db, &job, &env(&cfg, &backend, &cancel)).expect_err("fails");
        assert!(matches!(
            err,
            StageError::Failed {
                recoverable: true,
                ..
            }
        ));
        assert_eq!(backend.requests().len(), 1);
        let StageError::Failed { message, .. } = err else {
            return;
        };
        jobs::fail(db.conn(), job.id, &message, true).expect("fail");
        assert_eq!(
            request_artifact(&db, rid, ArtifactKind::Decisions, "qwen3.5:2b").expect("req"),
            Requested::Queued
        );
        assert_eq!(
            jobs::get(db.conn(), job.id)
                .expect("get")
                .expect("row")
                .status,
            jobs::JobStatus::Queued
        );
    }

    #[test]
    fn transcription_without_a_model_fails_but_can_be_retried() {
        let (dir, db, rid) = setup();
        let cfg = config(dir.path().join("r.db"));
        let cancel = AtomicBool::new(false);
        assert_eq!(
            request_transcription(&db, rid).expect("req"),
            Requested::Queued
        );
        assert_eq!(
            request_transcription(&db, rid).expect("req"),
            Requested::AlreadyRunning
        );
        let job = jobs::claim_next(db.conn()).expect("claim").expect("job");
        let err = run_job(&db, &job, &env(&cfg, &ScriptedBackend::ok(&[]), &cancel))
            .expect_err("no model");
        assert!(
            matches!(err, StageError::Failed { ref message, .. } if message.contains("Falta el modelo"))
        );
        assert_eq!(
            db.get_segments_by_recording(rid).expect("s").len(),
            3,
            "old text untouched"
        );
    }

    #[test]
    fn the_worker_thread_resumes_interrupted_jobs_and_runs_them() {
        let (dir, db, rid) = setup();
        let ids = db.get_segments_by_recording(rid).expect("segments");
        request_artifact(&db, rid, ArtifactKind::Decisions, "qwen3.5:2b").expect("req");
        jobs::claim_next(db.conn()).expect("claim");
        // The app quit while the job was running.
        let reply = format!(
            r#"{{"decisions":[{{"text":"Publicar el viernes","state":"confirmada","reasons":[],"replaces":null,"segment_ids":[{}],"quote":"Acordamos publicar el viernes"}}]}}"#,
            ids[1].id
        );
        let backend: Arc<dyn TextGenerator> = Arc::new(ScriptedBackend::ok(&[&reply]));
        let factory: BackendFactory = Arc::new(move |_| Ok(backend.clone()));
        let worker = Worker::start(config(dir.path().join("r.db")), factory, Box::new(|| {}));
        let mut done = false;
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(50));
            let job = jobs::latest(db.conn(), rid, Stage::Extract, Some("decisions"))
                .expect("q")
                .expect("row");
            if job.status == jobs::JobStatus::Done {
                done = true;
                break;
            }
        }
        worker.shutdown();
        assert!(done, "the interrupted job ran again");
        assert!(
            artifacts::latest(db.conn(), rid, ArtifactKind::Decisions)
                .expect("q")
                .expect("row")
                .valid
        );
    }

    /// Answers after a delay with JSON that never validates (so the job retries).
    struct SlowBackend;

    impl TextGenerator for SlowBackend {
        fn chat(&self, _request: &crate::notebook::llm::ChatRequest) -> Result<String, LlmError> {
            std::thread::sleep(Duration::from_millis(300));
            Ok("{}".to_string())
        }
    }

    #[test]
    fn closing_the_app_puts_the_running_job_back_in_the_queue() {
        let (dir, db, rid) = setup();
        request_artifact(&db, rid, ArtifactKind::Tasks, "qwen3.5:2b").expect("req");
        let backend: Arc<dyn TextGenerator> = Arc::new(SlowBackend);
        let factory: BackendFactory = Arc::new(move |_| Ok(backend.clone()));
        let worker = Worker::start(config(dir.path().join("r.db")), factory, Box::new(|| {}));
        let mut running = false;
        for _ in 0..100 {
            if worker.activity().is_some() {
                running = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(running, "the job started");
        assert!(
            worker.shutdown_and_wait(Duration::from_secs(5)),
            "joined in time"
        );
        let job = jobs::latest(db.conn(), rid, Stage::Extract, Some("tasks"))
            .expect("q")
            .expect("row");
        assert_eq!(
            job.status,
            jobs::JobStatus::Queued,
            "resumable, not cancelled"
        );
        assert!(artifacts::latest(db.conn(), rid, ArtifactKind::Tasks)
            .expect("q")
            .is_none());
    }

    #[test]
    fn waiting_for_shutdown_gives_up_after_the_timeout() {
        let (dir, db, rid) = setup();
        request_artifact(&db, rid, ArtifactKind::Tasks, "qwen3.5:2b").expect("req");
        // The job shows as running a moment before the model is called: wait until the
        // (stuck) model call itself has started.
        static CALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        struct Stuck;
        impl TextGenerator for Stuck {
            fn chat(
                &self,
                _request: &crate::notebook::llm::ChatRequest,
            ) -> Result<String, LlmError> {
                CALLED.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(3_000));
                Err(LlmError::Unreachable)
            }
        }
        let backend: Arc<dyn TextGenerator> = Arc::new(Stuck);
        let factory: BackendFactory = Arc::new(move |_| Ok(backend.clone()));
        let worker = Worker::start(config(dir.path().join("r.db")), factory, Box::new(|| {}));
        for _ in 0..1_000 {
            if CALLED.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(CALLED.load(Ordering::SeqCst), "the model was never called");
        let started = std::time::Instant::now();
        assert!(!worker.shutdown_and_wait(Duration::from_millis(100)));
        assert!(started.elapsed() < Duration::from_millis(2_000));
        // Still marked running in the database: the next start puts it back in the queue.
        let job = jobs::latest(db.conn(), rid, Stage::Extract, Some("tasks"))
            .expect("q")
            .expect("row");
        assert_eq!(job.status, jobs::JobStatus::Running);
        assert_eq!(jobs::resume_interrupted(db.conn()).expect("resume"), 1);
    }

    #[test]
    fn paused_workers_do_not_take_jobs() {
        let (dir, db, rid) = setup();
        let factory: BackendFactory = Arc::new(|_| Err(LlmError::Unreachable));
        let worker = Worker::start(config(dir.path().join("r.db")), factory, Box::new(|| {}));
        worker.set_paused(true);
        std::thread::sleep(Duration::from_millis(100));
        request_artifact(&db, rid, ArtifactKind::Tasks, "m").expect("req");
        worker.wake();
        std::thread::sleep(Duration::from_millis(300));
        let job = jobs::latest(db.conn(), rid, Stage::Extract, Some("tasks"))
            .expect("q")
            .expect("row");
        assert_eq!(job.status, jobs::JobStatus::Queued);
        worker.shutdown();
    }

    #[test]
    fn prompt_gate_waits_for_the_answer() {
        let gate = PromptGate::default();
        let asking = gate.clone();
        let handle = std::thread::spawn(move || {
            asking.approve(&OutboundPreview {
                provider: "http://192.0.2.1:11434".into(),
                model: "m".into(),
                text: "texto".into(),
            })
        });
        let mut pending = None;
        for _ in 0..100 {
            pending = gate.take_pending();
            if pending.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let pending = pending.expect("asked");
        assert_eq!(pending.preview.text, "texto");
        pending.answer(true);
        assert!(handle.join().expect("thread"));
    }

    #[test]
    fn legacy_wavs_are_read_as_16k_mono() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("old.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).expect("create");
        for _ in 0..48_000 {
            w.write_sample(16_384i16).expect("l");
            w.write_sample(0i16).expect("r");
        }
        w.finalize().expect("finalize");
        let samples = read_wav_mono_16k(&path).expect("read");
        assert_eq!(samples.len(), 16_000);
        assert!((samples[100] - 0.25).abs() < 1e-3);
    }

    #[test]
    fn activity_labels_follow_the_interface_language() {
        use crate::i18n::{with_lang, Lang};
        let activity = Activity {
            job_id: 1,
            recording_id: 1,
            stage: Stage::Extract,
            kind: Some("tasks".to_string()),
            progress: -1,
        };
        assert_eq!(
            with_lang(Lang::En, || activity.label()),
            "Creating \"Tasks\" with local AI…"
        );
        assert_eq!(
            with_lang(Lang::Es, || activity.label()),
            "Creando «Tareas» con la IA local…"
        );
    }

    use crate::capture::TrackKind;
    use crate::i18n::{with_lang, Lang};

    fn track_seg(track: TrackKind, start: f64, end: f64) -> TrackSegment {
        TrackSegment {
            track,
            start_sec: start,
            end_sec: end,
            text: "x".into(),
        }
    }

    /// FR-0: without the browser extension (no meeting rows) every label stays as today.
    #[test]
    fn without_a_meeting_timeline_speakers_keep_channel_labels() {
        let (_dir, db, id) = setup();
        let segments = [
            track_seg(TrackKind::System, 0.0, 2.0),
            track_seg(TrackKind::Mic, 1.0, 3.0),
        ];
        let voices = MeetingVoices::of_recording(&db, id);
        assert_eq!(voices, MeetingVoices::default());
        assert_eq!(voices.labels(&segments), vec!["Sistema", "Micrófono"]);
        // A linked capture session without meeting data changes nothing either.
        db.insert_recording_session("s-none", "/r/s")
            .expect("session");
        db.link_session_to_recording("s-none", id).expect("link");
        let voices = MeetingVoices::of_recording(&db, id);
        assert_eq!(voices.labels(&segments), vec!["Sistema", "Micrófono"]);
        // Without a timeline nothing is split, even with word times.
        let seg = crate::transcription::TranscriptSegment {
            start_sec: 0.0,
            end_sec: 4.0,
            text: "a b".into(),
            words: vec![word(0.0, 1.0, " a"), word(2.0, 4.0, " b")],
        };
        assert_eq!(voices.split(TrackKind::System, seg).len(), 1);
    }

    fn word(start: f64, end: f64, text: &str) -> crate::transcription::WordTiming {
        crate::transcription::WordTiming {
            start_sec: start,
            end_sec: end,
            text: text.into(),
        }
    }

    fn link_meeting(db: &Database, id: i64) {
        db.insert_recording_session("s-meet", "/r/s")
            .expect("session");
        db.link_session_to_recording("s-meet", id).expect("link");
        crate::meeting::upsert_meeting(
            db.conn(),
            &crate::meeting::MeetingRecord {
                session_id: "s-meet".into(),
                meet_code: "abc-defg-hij".into(),
                ..Default::default()
            },
        )
        .expect("meeting");
    }

    fn event(db: &Database, at: f64, names: &[&str]) {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        crate::meeting::insert_speaker_event(db.conn(), "s-meet", at, &names).expect("event");
    }

    #[test]
    fn meeting_timeline_names_system_segments_and_your_name_the_microphone() {
        let (_dir, db, id) = setup();
        link_meeting(&db, id);
        event(&db, 0.0, &["Laura"]);
        event(&db, 5.0, &["Ana"]);
        event(&db, 9.0, &["Ana", "Luis"]);
        let segments = [
            track_seg(TrackKind::System, 0.5, 4.0),
            track_seg(TrackKind::Mic, 1.0, 3.0),
            track_seg(TrackKind::System, 5.5, 8.0),
            track_seg(TrackKind::System, 9.0, 12.0),
        ];
        let voices = MeetingVoices::of_recording(&db, id);
        let labels = with_lang(Lang::Es, || voices.labels(&segments));
        assert_eq!(labels, vec!["Laura", "Micrófono", "Ana", "Ana y Luis"]);
        crate::meeting::set_self_name(db.conn(), "s-meet", "Gustavo").expect("self");
        let voices = MeetingVoices::of_recording(&db, id);
        let labels = with_lang(Lang::En, || voices.labels(&segments));
        assert_eq!(labels, vec!["Laura", "Gustavo", "Ana", "Ana and Luis"]);
    }

    #[test]
    fn whisper_vocabulary_adds_meeting_names_only_when_there_is_a_meeting() {
        let (_dir, db, id) = setup();
        let voices = MeetingVoices::of_recording(&db, id);
        assert_eq!(voices.prompt("Postgres"), Some("Postgres.".into()));
        assert_eq!(voices.prompt(""), None);
        link_meeting(&db, id);
        crate::meeting::upsert_meeting(
            db.conn(),
            &crate::meeting::MeetingRecord {
                session_id: "s-meet".into(),
                meet_code: "abc-defg-hij".into(),
                title: Some("Kubernetes review".into()),
                participants: vec!["Ana".into(), "Luis".into()],
                ..Default::default()
            },
        )
        .expect("meeting");
        crate::meeting::set_self_name(db.conn(), "s-meet", "Gustavo").expect("self");
        event(&db, 1.0, &["Marta", "ana"]);
        let voices = MeetingVoices::of_recording(&db, id);
        assert_eq!(
            voices.prompt("Postgres"),
            Some("Postgres, Ana, Luis, Gustavo, Marta, Kubernetes, review.".into())
        );
    }

    #[test]
    fn system_segments_split_at_speaker_changes_and_the_microphone_never() {
        let (_dir, db, id) = setup();
        link_meeting(&db, id);
        event(&db, 0.0, &["Laura"]);
        event(&db, 2.1, &["Ana"]);
        let voices = MeetingVoices::of_recording(&db, id);
        let seg = || crate::transcription::TranscriptSegment {
            start_sec: 0.0,
            end_sec: 4.0,
            text: "Hola a todos. Gracias Laura.".into(),
            words: vec![
                word(0.0, 0.5, " Hola"),
                word(0.5, 0.8, " a"),
                word(0.8, 1.6, " todos."),
                word(2.0, 2.8, " Gracias"),
                word(2.8, 3.9, " Laura."),
            ],
        };
        let pieces = voices.split(TrackKind::System, seg());
        let got: Vec<(f64, f64, &str)> = pieces
            .iter()
            .map(|p| (p.start_sec, p.end_sec, p.text.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![(0.0, 2.0, "Hola a todos."), (2.0, 4.0, "Gracias Laura.")]
        );
        assert!(pieces.iter().all(|p| p.track == TrackKind::System));
        assert_eq!(voices.labels(&pieces), vec!["Laura", "Ana"]);
        // The microphone track is the local person: never split.
        let mic = voices.split(TrackKind::Mic, seg());
        assert_eq!(mic.len(), 1);
        assert_eq!(mic[0].text, "Hola a todos. Gracias Laura.");
        // Without word times: segment-level assignment (as before).
        let plain = crate::transcription::TranscriptSegment {
            words: Vec::new(),
            ..seg()
        };
        assert_eq!(voices.split(TrackKind::System, plain).len(), 1);
    }
}
