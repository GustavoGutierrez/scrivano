//! The embedded AI: llama.cpp in the `scrivano-llm` sidecar process.
//!
//! * The sidecar is found next to Scrivano's own executable (then `$SNAP/bin`), or at
//!   `SCRIVANO_LLM_SIDECAR`. It is started on the first request, talks JSON lines over
//!   stdin/stdout (never a network port) and exits by itself after an idle time, which
//!   gives all of its memory (RAM and VRAM) back.
//! * It gets a whitelisted environment: none of the person's `GGML_*`, `LLAMA_*`,
//!   `CUDA_*`, `OMP_*` or `KMP_*` settings (meant for their own llama.cpp tools) leak in.
//! * Every wait has a time limit; a sidecar that crashes or stops answering is killed
//!   and reported, never waited on forever. When it dies while using the GPU, it is
//!   started again on the CPU and the request is retried once.
//! * Jobs take the GPU lease ([`crate::gpu_lease`]) so Whisper and the model never
//!   hold the graphics card at the same time.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use scrivano_llm_protocol::{
    from_line, sidecar_file_name, to_line, DeviceInfo, DeviceKind, ErrorCode, Finish,
    GenerationStats, GpuPolicy, Message, Request, Response, Sampling, ENV_FORCE_CPU, ENV_IDLE_SECS,
    PROTOCOL_VERSION,
};
use serde::Serialize;

use super::llm::{json_payload, ChatRequest, LlmError, TextGenerator};
use crate::gpu_lease::{GpuCoordinator, GpuUser};

/// Environment variable that points at the sidecar executable (development, tests).
pub const ENV_SIDECAR: &str = "SCRIVANO_LLM_SIDECAR";

/// Context window used when the settings do not choose one. Qwen 3.5 and Gemma 4 keep
/// a small cache per token, so 16 k fits comfortably next to the model.
pub const DEFAULT_CONTEXT: u32 = 16_384;

/// Settings of the embedded AI.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddedConfig {
    /// Sidecar executable; `None` = [`locate_sidecar`].
    pub sidecar: Option<PathBuf>,
    pub model_path: PathBuf,
    pub n_ctx: u32,
    /// Never use the GPU.
    pub force_cpu: bool,
    /// Longest time one request may take.
    pub request_timeout: Duration,
    /// Longest silence of the sidecar while it loads or writes.
    pub stall_timeout: Duration,
    /// Longest wait for the sidecar to start.
    pub start_timeout: Duration,
    /// Seconds without requests after which the sidecar exits.
    pub idle_secs: u64,
    pub max_tokens: u32,
}

impl Default for EmbeddedConfig {
    fn default() -> Self {
        Self {
            sidecar: None,
            model_path: PathBuf::new(),
            n_ctx: DEFAULT_CONTEXT,
            force_cpu: false,
            request_timeout: Duration::from_secs(600),
            stall_timeout: Duration::from_secs(180),
            start_timeout: Duration::from_secs(30),
            idle_secs: 120,
            max_tokens: 4096,
        }
    }
}

impl EmbeddedConfig {
    /// The configuration for `model_path` from Ajustes → IA: context size (0 = the
    /// default), time limit and "solo el procesador".
    pub fn from_settings(
        settings: &crate::audio_devices::AppSettings,
        model_path: PathBuf,
    ) -> Self {
        let defaults = Self::default();
        Self {
            model_path,
            n_ctx: match settings.ollama_context {
                0 => DEFAULT_CONTEXT,
                n => n,
            },
            force_cpu: settings.embedded_cpu_only,
            request_timeout: Duration::from_secs(settings.ollama_timeout_secs.max(30)),
            ..defaults
        }
    }
}

// ── Finding and starting the sidecar ─────────────────────────────────────────

/// Where the sidecar is: `explicit`, then `SCRIVANO_LLM_SIDECAR`, then next to the
/// app's executable, then `$SNAP/bin`. `exists` is injected for tests.
pub fn locate_sidecar(
    explicit: Option<&Path>,
    env_override: Option<&str>,
    exe_dir: Option<&Path>,
    snap: Option<&str>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return exists(path).then(|| path.to_path_buf());
    }
    let name = sidecar_file_name();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = env_override.filter(|p| !p.trim().is_empty()) {
        candidates.push(PathBuf::from(path));
    }
    if let Some(dir) = exe_dir {
        candidates.push(dir.join(&name));
    }
    if let Some(snap) = snap.filter(|s| !s.is_empty()) {
        candidates.push(Path::new(snap).join(&name));
        candidates.push(Path::new(snap).join("bin").join(&name));
    }
    candidates.into_iter().find(|p| exists(p))
}

/// [`locate_sidecar`] with this process's real environment.
pub fn find_sidecar(explicit: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    locate_sidecar(
        explicit,
        std::env::var(ENV_SIDECAR).ok().as_deref(),
        exe_dir.as_deref(),
        std::env::var("SNAP").ok().as_deref(),
        &|p| p.is_file(),
    )
}

/// Variables the sidecar may inherit. Everything else is dropped, in particular
/// llama.cpp/ggml settings meant for the person's own tools (an invalid
/// `GGML_VK_VISIBLE_DEVICES` aborts the process; `LLAMA_CACHE` would point at
/// `~/.cache/llama.cpp`).
fn inherited(key: &str) -> bool {
    const EXACT: [&str; 27] = [
        "PATH",
        "HOME",
        "USER",
        "LANG",
        "LANGUAGE",
        "TZ",
        "TMPDIR",
        "XDG_RUNTIME_DIR",
        "LD_LIBRARY_PATH",
        "SNAP",
        // Vulkan loader: driver manifests (snapd's opengl interface sets them).
        "VK_ICD_FILENAMES",
        "VK_DRIVER_FILES",
        "VK_ADD_DRIVER_FILES",
        // Which GPU on laptops with two (Mesa, NVIDIA PRIME).
        "DRI_PRIME",
        "MESA_VK_DEVICE_SELECT",
        "__NV_PRIME_RENDER_OFFLOAD",
        "__VK_LAYER_NV_OPTIMUS",
        "__GLX_VENDOR_LIBRARY_NAME",
        // The NVIDIA Vulkan driver lists no GPU without the display session.
        "DISPLAY",
        "XAUTHORITY",
        "WAYLAND_DISPLAY",
        // Windows essentials.
        "SYSTEMROOT",
        "WINDIR",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "LOCALAPPDATA",
    ];
    let upper = key.to_ascii_uppercase();
    EXACT.contains(&upper.as_str()) || upper.starts_with("LC_") || upper.starts_with("SNAP_")
}

const BLOCKED_PREFIXES: [&str; 5] = ["GGML_", "LLAMA_", "CUDA_", "OMP_", "KMP_"];

/// The sidecar's environment: the whitelisted variables of `vars` (never one with a
/// blocked prefix), plus ours.
pub fn sidecar_env(
    vars: impl IntoIterator<Item = (String, String)>,
    force_cpu: bool,
    idle_secs: u64,
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = vars
        .into_iter()
        .filter(|(k, _)| {
            let upper = k.to_ascii_uppercase();
            inherited(k) && !BLOCKED_PREFIXES.iter().any(|p| upper.starts_with(p))
        })
        .collect();
    env.push((ENV_IDLE_SECS.to_string(), idle_secs.to_string()));
    if force_cpu {
        env.push((ENV_FORCE_CPU.to_string(), "1".to_string()));
    }
    env
}

// ── Transport ────────────────────────────────────────────────────────────────

/// What came from the sidecar.
#[derive(Debug, Clone, PartialEq)]
pub enum Received {
    Message(Response),
    /// Nothing within the time limit.
    Silent,
    /// The process ended (or its output closed).
    Gone,
}

/// The sidecar can no longer receive requests (it ended or closed its input).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidecarGone;

/// A running sidecar (a real process, or a scripted one in tests).
pub trait Transport: Send {
    /// Sends one request.
    ///
    /// # Errors
    /// The sidecar is gone.
    fn send(&mut self, request: &Request) -> Result<(), SidecarGone>;
    fn recv(&mut self, timeout: Duration) -> Received;
    /// Ends the process now (it may already be gone).
    fn kill(&mut self);
}

/// Starts sidecars.
pub trait Spawner: Send + Sync {
    /// # Errors
    /// The executable is missing or cannot be started.
    fn spawn(&self, force_cpu: bool) -> Result<Box<dyn Transport>, LlmError>;
}

/// The real `scrivano-llm` process.
pub struct ProcessTransport {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Response>,
}

impl ProcessTransport {
    /// Starts `program` with the whitelisted environment.
    ///
    /// # Errors
    /// The executable cannot be started.
    pub fn start(program: &Path, force_cpu: bool, idle_secs: u64) -> std::io::Result<Self> {
        let mut command = Command::new(program);
        command
            .env_clear()
            .envs(sidecar_env(std::env::vars(), force_cpu, idle_secs))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(dir) = program.parent() {
            command.current_dir(dir);
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("scrivano-llm-reader".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    // Anything that is not a protocol line (a stray log) is skipped.
                    if let Ok(response) = from_line::<Response>(&line) {
                        if tx.send(response).is_err() {
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            child,
            stdin,
            lines: rx,
        })
    }
}

impl Transport for ProcessTransport {
    fn send(&mut self, request: &Request) -> Result<(), SidecarGone> {
        let line = to_line(request).map_err(|_| SidecarGone)?;
        let stdin = self.stdin.as_mut().ok_or(SidecarGone)?;
        writeln!(stdin, "{line}").map_err(|_| SidecarGone)?;
        stdin.flush().map_err(|_| SidecarGone)
    }

    fn recv(&mut self, timeout: Duration) -> Received {
        match self.lines.recv_timeout(timeout) {
            Ok(response) => Received::Message(response),
            Err(RecvTimeoutError::Timeout) => Received::Silent,
            Err(RecvTimeoutError::Disconnected) => Received::Gone,
        }
    }

    fn kill(&mut self) {
        self.stdin = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ProcessTransport {
    fn drop(&mut self) {
        // Closing stdin makes the sidecar exit by itself; make sure it is reaped.
        self.stdin = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts the real sidecar found by [`find_sidecar`].
pub struct ProcessSpawner {
    explicit: Option<PathBuf>,
    idle_secs: u64,
}

impl Spawner for ProcessSpawner {
    fn spawn(&self, force_cpu: bool) -> Result<Box<dyn Transport>, LlmError> {
        let program = find_sidecar(self.explicit.as_deref()).ok_or_else(|| {
            LlmError::Embedded(
                tr!(
                    es: "No se encontró el motor de la IA integrada (scrivano-llm). Reinstala \
                 Scrivano o elige otro proveedor en Ajustes → IA.",
                    en: "The integrated AI engine (scrivano-llm) was not found. Reinstall \
                     Scrivano or choose another provider in Settings > AI."
                )
                .to_string(),
            )
        })?;
        let transport =
            ProcessTransport::start(&program, force_cpu, self.idle_secs).map_err(|e| {
                eprintln!("[llm] no se pudo iniciar scrivano-llm: {e}");
                LlmError::Embedded(
                    tr!(
                        es: "No se pudo iniciar la IA integrada.",
                        en: "Could not start the integrated AI."
                    )
                    .to_string(),
                )
            })?;
        Ok(Box::new(transport))
    }
}

/// Starts `program --probe` (no model is loaded) and returns the devices it reports,
/// or `None` when it does not start or answer within `timeout`.
pub fn probe_engine(program: &Path, force_cpu: bool, timeout: Duration) -> Option<Vec<DeviceInfo>> {
    let mut child = Command::new(program)
        .arg("--probe")
        .env_clear()
        .envs(sidecar_env(std::env::vars(), force_cpu, 5))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(Response::Ready {
                protocol, devices, ..
            }) = from_line::<Response>(&line)
            {
                let _ = tx.send((protocol, devices));
                return;
            }
        }
    });
    let result = rx.recv_timeout(timeout).ok();
    let _ = child.kill();
    let _ = child.wait();
    result
        .filter(|(protocol, _)| *protocol == PROTOCOL_VERSION)
        .map(|(_, devices)| devices)
}

// ── Client ───────────────────────────────────────────────────────────────────

/// How the model was loaded (for the settings and the health check).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoadReport {
    pub device: DeviceKind,
    pub gpu_name: Option<String>,
    pub gpu_layers: u32,
    pub total_layers: u32,
    pub n_ctx: u32,
    pub load_ms: u64,
    /// Measured from the app (process start included).
    pub wall_ms: u64,
    /// The GPU failed and the model runs on the CPU instead.
    pub fell_back_to_cpu: bool,
}

impl LoadReport {
    /// "Tarjeta gráfica (NVIDIA …)", "Procesador", "Tarjeta gráfica y procesador".
    pub fn device_label(&self) -> String {
        let gpu = self.gpu_name.as_deref().unwrap_or("Vulkan");
        match self.device {
            DeviceKind::Gpu => trf!(es: "Tarjeta gráfica ({gpu})", en: "Graphics card ({gpu})"),
            DeviceKind::Mixed => trf!(
                es: "Tarjeta gráfica ({gpu}) y procesador",
                en: "Graphics card ({gpu}) and processor"
            ),
            DeviceKind::Cpu => tr!(es: "Procesador (CPU)", en: "Processor (CPU)").to_string(),
        }
    }
}

/// One finished generation.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunReport {
    pub stats: GenerationStats,
    pub finish: Finish,
    pub wall_ms: u64,
    pub schema: bool,
}

struct Running {
    transport: Box<dyn Transport>,
    cpu: bool,
    loaded: bool,
    devices: Vec<DeviceInfo>,
}

#[derive(Default)]
struct Inner {
    running: Option<Running>,
    gpu_failed: bool,
    next_id: u64,
    last_load: Option<LoadReport>,
    history: Vec<RunReport>,
}

/// Why one attempt failed.
enum Failure {
    /// The sidecar died or stopped answering: worth one retry on the CPU.
    Crashed,
    Error(LlmError),
}

/// The embedded AI behind [`TextGenerator`].
pub struct EmbeddedLlama {
    config: EmbeddedConfig,
    spawner: Box<dyn Spawner>,
    gpu: Option<&'static GpuCoordinator>,
    inner: Arc<Mutex<Inner>>,
}

impl EmbeddedLlama {
    /// The real sidecar, not coordinated with Whisper (tests and benchmarks).
    pub fn new(config: EmbeddedConfig) -> Self {
        let spawner = ProcessSpawner {
            explicit: config.sidecar.clone(),
            idle_secs: config.idle_secs,
        };
        Self::with_spawner(config, Box::new(spawner))
    }

    /// The real sidecar sharing the GPU with Whisper through `gpu`.
    pub fn coordinated(config: EmbeddedConfig, gpu: &'static GpuCoordinator) -> Self {
        let mut llama = Self::new(config);
        llama.gpu = Some(gpu);
        let inner = Arc::downgrade(&llama.inner);
        gpu.register(GpuUser::TextModel, llama.owner_key(), move || {
            if let Some(inner) = inner.upgrade() {
                stop(&inner);
            }
        });
        llama
    }

    pub fn with_spawner(config: EmbeddedConfig, spawner: Box<dyn Spawner>) -> Self {
        Self {
            config,
            spawner,
            gpu: None,
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    /// Identity of this engine for the GPU coordinator.
    fn owner_key(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }

    pub fn config(&self) -> &EmbeddedConfig {
        &self.config
    }

    /// How the model was loaded last time.
    pub fn last_load(&self) -> Option<LoadReport> {
        self.inner.lock().ok().and_then(|i| i.last_load.clone())
    }

    /// Every generation so far (measurements).
    pub fn history(&self) -> Vec<RunReport> {
        self.inner
            .lock()
            .map(|i| i.history.clone())
            .unwrap_or_default()
    }

    /// Devices the sidecar reported when it started.
    pub fn devices(&self) -> Vec<DeviceInfo> {
        self.inner
            .lock()
            .ok()
            .and_then(|i| i.running.as_ref().map(|r| r.devices.clone()))
            .unwrap_or_default()
    }

    /// Generates a reply to `messages` (free text when `schema` is `None`).
    ///
    /// # Errors
    /// The sidecar is missing, crashed twice, timed out, or the model failed.
    pub fn generate(
        &self,
        messages: Vec<Message>,
        schema: Option<serde_json::Value>,
        max_tokens: u32,
    ) -> Result<(String, RunReport), LlmError> {
        let _lease = self.gpu.map(|gpu| gpu.acquire(GpuUser::TextModel));
        let mut inner = self.inner.lock().map_err(|_| {
            LlmError::Embedded(
                tr!(
                    es: "La IA integrada no responde.",
                    en: "The integrated AI is not responding."
                )
                .to_string(),
            )
        })?;
        let mut attempts = 0;
        loop {
            attempts += 1;
            let result = self.attempt(&mut inner, &messages, schema.as_ref(), max_tokens);
            match result {
                Ok((text, report)) => {
                    inner.history.push(report.clone());
                    return Ok((text, report));
                }
                Err(Failure::Error(e)) => return Err(e),
                Err(Failure::Crashed) => {
                    let was_gpu = inner.running.as_ref().is_some_and(|r| !r.cpu);
                    if let Some(mut running) = inner.running.take() {
                        running.transport.kill();
                    }
                    if was_gpu && attempts == 1 && !self.config.force_cpu {
                        eprintln!("[llm] la IA integrada falló en la GPU: se usa el procesador");
                        inner.gpu_failed = true;
                        continue;
                    }
                    return Err(LlmError::Embedded(
                        tr!(
                            es: "La IA integrada se cerró inesperadamente. Inténtalo de nuevo; si \
                         vuelve a pasar, elige un modelo más ligero en Ajustes → IA.",
                            en: "The integrated AI closed unexpectedly. Try again; if it \
                             happens again, choose a lighter model in Settings > AI."
                        )
                        .to_string(),
                    ));
                }
            }
        }
    }

    fn attempt(
        &self,
        inner: &mut Inner,
        messages: &[Message],
        schema: Option<&serde_json::Value>,
        max_tokens: u32,
    ) -> Result<(String, RunReport), Failure> {
        self.ensure_loaded(inner)?;
        inner.next_id += 1;
        let id = inner.next_id;
        let Some(running) = inner.running.as_mut() else {
            return Err(Failure::Crashed);
        };
        let request = Request::Generate {
            id,
            messages: messages.to_vec(),
            json_schema: schema.cloned(),
            sampling: Sampling::default(),
            max_tokens,
        };
        let start = Instant::now();
        if running.transport.send(&request).is_err() {
            return Err(Failure::Crashed);
        }
        let deadline = start + self.config.request_timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // Ask nicely, then stop the process: it may be stuck in the driver.
                let _ = running.transport.send(&Request::Cancel { id });
                running.transport.kill();
                inner.running = None;
                return Err(Failure::Error(LlmError::Embedded(
                    tr!(
                        es: "La IA integrada tardó demasiado. Puedes reintentarlo o subir el tiempo \
                     máximo en Ajustes → IA.",
                        en: "The integrated AI took too long. You can retry or raise the time \
                         limit in Settings > AI."
                    )
                    .to_string(),
                )));
            }
            match running.transport.recv(left.min(self.config.stall_timeout)) {
                Received::Message(Response::Token { .. }) => {}
                Received::Message(Response::Done {
                    id: done,
                    text,
                    finish,
                    stats,
                }) if done == id => {
                    let report = RunReport {
                        stats,
                        finish,
                        wall_ms: start.elapsed().as_millis() as u64,
                        schema: schema.is_some(),
                    };
                    let text = if schema.is_some() {
                        json_payload(&text).to_string()
                    } else {
                        text.trim().to_string()
                    };
                    return Ok((text, report));
                }
                Received::Message(Response::Error {
                    id: Some(failed),
                    code,
                    message,
                }) if failed == id => {
                    eprintln!("[llm] generación fallida ({code:?})");
                    let _ = message;
                    return Err(Failure::Error(generation_error(code)));
                }
                Received::Message(Response::Bye { .. }) | Received::Gone => {
                    return Err(Failure::Crashed)
                }
                Received::Message(_) => {}
                Received::Silent => {
                    if Instant::now() >= deadline {
                        continue;
                    }
                    // Silent for the whole stall timeout while generating: stuck.
                    running.transport.kill();
                    return Err(Failure::Crashed);
                }
            }
        }
    }

    /// Starts the sidecar and loads the model if needed.
    fn ensure_loaded(&self, inner: &mut Inner) -> Result<(), Failure> {
        let cpu = self.config.force_cpu || inner.gpu_failed;
        if inner.running.as_ref().is_some_and(|r| r.cpu != cpu) {
            if let Some(mut running) = inner.running.take() {
                running.transport.kill();
            }
        }
        if inner.running.as_ref().is_some_and(|r| r.loaded) {
            return Ok(());
        }
        let start = Instant::now();
        if inner.running.is_none() {
            let mut transport = self.spawner.spawn(cpu).map_err(Failure::Error)?;
            let devices = match transport.recv(self.config.start_timeout) {
                Received::Message(Response::Ready {
                    protocol, devices, ..
                }) if protocol == PROTOCOL_VERSION => devices,
                Received::Message(Response::Ready { .. }) => {
                    transport.kill();
                    return Err(Failure::Error(LlmError::Embedded(
                        tr!(
                            es: "El motor de la IA integrada no corresponde a esta versión de \
                         Scrivano. Reinstala Scrivano.",
                            en: "The integrated AI engine does not match this version of \
                             Scrivano. Reinstall Scrivano."
                        )
                        .to_string(),
                    )));
                }
                _ => {
                    transport.kill();
                    return Err(if cpu {
                        Failure::Error(LlmError::Embedded(
                            tr!(
                                es: "La IA integrada no pudo arrancar en este equipo.",
                                en: "The integrated AI could not start on this computer."
                            )
                            .to_string(),
                        ))
                    } else {
                        Failure::Crashed
                    });
                }
            };
            inner.running = Some(Running {
                transport,
                cpu,
                loaded: false,
                devices,
            });
        }
        let Some(running) = inner.running.as_mut() else {
            return Err(Failure::Crashed);
        };
        let load = Request::Load {
            model_path: self.config.model_path.to_string_lossy().into_owned(),
            n_ctx: self.config.n_ctx,
            gpu: if cpu { GpuPolicy::Cpu } else { GpuPolicy::Auto },
        };
        if running.transport.send(&load).is_err() {
            return Err(Failure::Crashed);
        }
        loop {
            match running.transport.recv(self.config.stall_timeout) {
                Received::Message(Response::LoadProgress { .. }) => {}
                Received::Message(Response::Loaded {
                    device,
                    gpu_name,
                    gpu_layers,
                    total_layers,
                    n_ctx,
                    load_ms,
                }) => {
                    running.loaded = true;
                    inner.last_load = Some(LoadReport {
                        device,
                        gpu_name,
                        gpu_layers,
                        total_layers,
                        n_ctx,
                        load_ms,
                        wall_ms: start.elapsed().as_millis() as u64,
                        fell_back_to_cpu: inner.gpu_failed,
                    });
                    return Ok(());
                }
                Received::Message(Response::Error { id: None, code, .. }) => {
                    if !cpu && code != ErrorCode::BadRequest && self.config.model_path.is_file() {
                        // The file is there: the GPU path failed.
                        return Err(Failure::Crashed);
                    }
                    return Err(Failure::Error(LlmError::Embedded(
                        tr!(
                            es: "No se pudo cargar el modelo de la IA integrada. Comprueba que está \
                         descargado en Ajustes → IA.",
                            en: "Could not load the integrated AI model. Check that it is \
                             downloaded in Settings > AI."
                        )
                        .to_string(),
                    )));
                }
                Received::Message(_) => {}
                Received::Silent | Received::Gone => return Err(Failure::Crashed),
            }
        }
    }

    /// Short Spanish prompt to measure the speed ("Probar" in Ajustes → IA).
    ///
    /// # Errors
    /// Same as [`EmbeddedLlama::generate`].
    pub fn speed_test(&self) -> Result<SpeedTest, LlmError> {
        // Warm-up: the first generation on a graphics card also compiles its shaders,
        // which would make a first-time measurement look several times slower.
        self.generate(vec![Message::user("Hola")], None, 4)?;
        let messages = vec![
            // AI prompt (owned by the prompt texts, not the interface). i18n-ignore
            Message::system("Responde en español, en una sola frase."), // i18n-ignore
            Message::user(
                // i18n-ignore
                "Resume esta reunión: «Ana revisará el presupuesto el jueves y Luis \
                 publicará la versión el viernes».",
            ),
        ];
        let (text, report) = self.generate(messages, None, 96)?;
        Ok(SpeedTest {
            text,
            tokens_per_second: report.stats.tokens_per_second().unwrap_or(0.0),
            prompt_tokens_per_second: report.stats.prompt_tokens_per_second().unwrap_or(0.0),
            load: self.last_load(),
        })
    }

    /// Ends the sidecar now (frees all its memory).
    pub fn shutdown(&self) {
        stop(&self.inner);
    }
}

fn stop(inner: &Mutex<Inner>) {
    let running = inner.lock().ok().and_then(|mut i| i.running.take());
    if let Some(mut running) = running {
        if running.transport.send(&Request::Shutdown).is_ok() {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                match running.transport.recv(Duration::from_millis(200)) {
                    Received::Message(Response::Bye { .. }) | Received::Gone => break,
                    _ => {}
                }
            }
        }
        running.transport.kill();
    }
}

impl Drop for EmbeddedLlama {
    fn drop(&mut self) {
        if let Some(gpu) = self.gpu {
            gpu.unregister(GpuUser::TextModel, self.owner_key());
        }
        stop(&self.inner);
    }
}

fn generation_error(code: ErrorCode) -> LlmError {
    LlmError::Embedded(
        match code {
            ErrorCode::ContextOverflow => tr!(
                es: "La reunión no cabe en la memoria de la IA integrada. Sube el tamaño del \
                 contexto en Ajustes → IA.",
                en: "The meeting does not fit in the integrated AI's memory. Raise the context \
                 size in Settings > AI."
            ),
            ErrorCode::Schema => tr!(
                es: "La IA integrada no pudo preparar el formato de la respuesta.",
                en: "The integrated AI could not prepare the answer format."
            ),
            ErrorCode::NotLoaded => tr!(
                es: "La IA integrada no tenía el modelo cargado.",
                en: "The integrated AI did not have the model loaded."
            ),
            _ => tr!(
                es: "La IA integrada falló al escribir la respuesta.",
                en: "The integrated AI failed while writing the answer."
            ),
        }
        .to_string(),
    )
}

/// Result of "Probar".
#[derive(Debug, Clone, PartialEq)]
pub struct SpeedTest {
    pub text: String,
    pub tokens_per_second: f64,
    pub prompt_tokens_per_second: f64,
    pub load: Option<LoadReport>,
}

impl SpeedTest {
    /// The speed in plain words.
    pub fn verdict(&self) -> &'static str {
        speed_verdict(self.tokens_per_second)
    }
}

/// Plain-language speed for a generation rate (tokens per second).
pub fn speed_verdict(tokens_per_second: f64) -> &'static str {
    if tokens_per_second >= 25.0 {
        tr!(
            es: "Muy rápida: un resumen tarda unos segundos.",
            en: "Very fast: a summary takes a few seconds."
        )
    } else if tokens_per_second >= 10.0 {
        tr!(
            es: "Rápida: un resumen tarda menos de un minuto.",
            en: "Fast: a summary takes less than a minute."
        )
    } else if tokens_per_second >= 4.0 {
        tr!(
            es: "Aceptable: un resumen puede tardar uno o dos minutos.",
            en: "Acceptable: a summary may take one or two minutes."
        )
    } else {
        tr!(
            es: "Lenta en este equipo: prueba un modelo más ligero.",
            en: "Slow on this computer: try a lighter model."
        )
    }
}

impl TextGenerator for EmbeddedLlama {
    fn chat(&self, request: &ChatRequest) -> Result<String, LlmError> {
        let messages = vec![
            Message::system(request.system.clone()),
            Message::user(request.user.clone()),
        ];
        self.generate(
            messages,
            Some(request.schema.clone()),
            self.config.max_tokens,
        )
        .map(|(text, _)| text)
    }

    fn context_length(&self, _model: &str) -> Option<usize> {
        Some(self.config.n_ctx as usize)
    }

    fn release(&self) {
        stop(&self.inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::VecDeque;

    // ── Locating and environment ────────────────────────────────────────────

    #[test]
    fn the_sidecar_is_looked_for_in_order() {
        let name = sidecar_file_name();
        let exe = PathBuf::from("/opt/scrivano");
        let only = |wanted: PathBuf| move |p: &Path| p == wanted;
        let next_to_app = exe.join(&name);
        assert_eq!(
            locate_sidecar(None, None, Some(&exe), None, &only(next_to_app.clone())),
            Some(next_to_app.clone())
        );
        let snap_bin = PathBuf::from("/snap/scrivano/7/bin").join(&name);
        assert_eq!(
            locate_sidecar(
                None,
                None,
                Some(&exe),
                Some("/snap/scrivano/7"),
                &only(snap_bin.clone())
            ),
            Some(snap_bin)
        );
        assert_eq!(
            locate_sidecar(None, Some("/dev/llm"), Some(&exe), None, &|_: &Path| true),
            Some(PathBuf::from("/dev/llm")),
            "the override wins"
        );
        assert_eq!(
            locate_sidecar(Some(Path::new("/x/llm")), None, None, None, &|_: &Path| {
                false
            }),
            None,
            "an explicit path is not replaced by another"
        );
        assert_eq!(
            locate_sidecar(None, None, None, None, &|_: &Path| true),
            None
        );
    }

    #[test]
    fn the_environment_is_whitelisted_and_never_leaks_llama_settings() {
        let vars = [
            ("PATH", "/usr/bin"),
            ("HOME", "/home/a"),
            ("LC_ALL", "es_ES.UTF-8"),
            ("LD_LIBRARY_PATH", "/snap/lib"),
            ("SNAP_USER_COMMON", "/c"),
            ("VK_ICD_FILENAMES", "/v.json"),
            ("GGML_VK_VISIBLE_DEVICES", "7"),
            ("LLAMA_CACHE", "/home/a/.cache/llama.cpp"),
            ("CUDA_VISIBLE_DEVICES", "0"),
            ("OMP_NUM_THREADS", "1"),
            ("KMP_AFFINITY", "x"),
            ("OPENAI_API_KEY", "secret"),
            ("DISPLAY", ":0"),
            ("XAUTHORITY", "/run/user/1000/gdm/Xauthority"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("__NV_PRIME_RENDER_OFFLOAD", "1"),
            ("__VK_LAYER_NV_optimus", "NVIDIA_only"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        let env = sidecar_env(vars, false, 120);
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "PATH",
                "HOME",
                "LC_ALL",
                "LD_LIBRARY_PATH",
                "SNAP_USER_COMMON",
                "VK_ICD_FILENAMES",
                "DISPLAY",
                "XAUTHORITY",
                "WAYLAND_DISPLAY",
                "__NV_PRIME_RENDER_OFFLOAD",
                "__VK_LAYER_NV_optimus",
                ENV_IDLE_SECS
            ]
        );
        let cpu = sidecar_env(Vec::new(), true, 30);
        assert!(cpu.contains(&(ENV_FORCE_CPU.to_string(), "1".to_string())));
        assert!(cpu.contains(&(ENV_IDLE_SECS.to_string(), "30".to_string())));
    }

    // ── Protocol with a scripted sidecar ────────────────────────────────────

    /// What a scripted sidecar does after each request.
    #[derive(Clone)]
    enum Script {
        /// Replies to the next request with these messages.
        Reply(Vec<Received>),
    }

    struct FakeTransport {
        ready: Option<Received>,
        script: VecDeque<Script>,
        queue: VecDeque<Received>,
        sent: Arc<Mutex<Vec<Request>>>,
        killed: Arc<Mutex<u32>>,
    }

    impl Transport for FakeTransport {
        fn send(&mut self, request: &Request) -> Result<(), SidecarGone> {
            if let Ok(mut s) = self.sent.lock() {
                s.push(request.clone());
            }
            if matches!(request, Request::Cancel { .. } | Request::Shutdown) {
                return Ok(());
            }
            match self.script.pop_front() {
                Some(Script::Reply(r)) => self.queue.extend(r),
                None => self.queue.push_back(Received::Gone),
            }
            Ok(())
        }

        fn recv(&mut self, _timeout: Duration) -> Received {
            if let Some(ready) = self.ready.take() {
                return ready;
            }
            self.queue.pop_front().unwrap_or(Received::Silent)
        }

        fn kill(&mut self) {
            if let Ok(mut k) = self.killed.lock() {
                *k += 1;
            }
        }
    }

    /// One scripted process per spawn, recording the CPU flag of each.
    struct FakeSpawner {
        processes: Mutex<VecDeque<(Option<Received>, Vec<Script>)>>,
        spawned: Arc<Mutex<Vec<bool>>>,
        sent: Arc<Mutex<Vec<Request>>>,
        killed: Arc<Mutex<u32>>,
    }

    impl FakeSpawner {
        fn new(processes: Vec<(Option<Received>, Vec<Script>)>) -> Self {
            Self {
                processes: Mutex::new(processes.into()),
                spawned: Arc::default(),
                sent: Arc::default(),
                killed: Arc::default(),
            }
        }
    }

    impl Spawner for FakeSpawner {
        fn spawn(&self, force_cpu: bool) -> Result<Box<dyn Transport>, LlmError> {
            if let Ok(mut s) = self.spawned.lock() {
                s.push(force_cpu);
            }
            let (ready, script) = self
                .processes
                .lock()
                .ok()
                .and_then(|mut p| p.pop_front())
                .ok_or_else(|| LlmError::Embedded("no more".into()))?;
            Ok(Box::new(FakeTransport {
                ready,
                script: script.into(),
                queue: VecDeque::new(),
                sent: self.sent.clone(),
                killed: self.killed.clone(),
            }))
        }
    }

    fn ready() -> Option<Received> {
        Some(Received::Message(Response::Ready {
            protocol: PROTOCOL_VERSION,
            version: "test".into(),
            devices: vec![],
        }))
    }

    fn loaded(device: DeviceKind) -> Script {
        Script::Reply(vec![
            Received::Message(Response::LoadProgress { fraction: 0.5 }),
            Received::Message(Response::Loaded {
                device,
                gpu_name: (device != DeviceKind::Cpu).then(|| "RTX".to_string()),
                gpu_layers: if device == DeviceKind::Cpu { 0 } else { 33 },
                total_layers: 33,
                n_ctx: 16384,
                load_ms: 10,
            }),
        ])
    }

    fn done(id: u64, text: &str) -> Script {
        Script::Reply(vec![
            Received::Message(Response::Token {
                id,
                text: "x".into(),
            }),
            Received::Message(Response::Done {
                id,
                text: text.into(),
                finish: Finish::Stop,
                stats: GenerationStats {
                    prompt_tokens: 100,
                    prompt_ms: 50,
                    generated_tokens: 20,
                    generation_ms: 500,
                },
            }),
        ])
    }

    fn request() -> ChatRequest {
        ChatRequest {
            model: "qwen3.5-4b-q4_k_m".into(),
            system: "sistema".into(),
            user: "datos".into(),
            schema: json!({"type": "object"}),
            num_ctx: None,
        }
    }

    fn config() -> EmbeddedConfig {
        EmbeddedConfig {
            model_path: PathBuf::from("/nonexistent/model.gguf"),
            stall_timeout: Duration::from_millis(50),
            start_timeout: Duration::from_millis(50),
            request_timeout: Duration::from_secs(5),
            ..EmbeddedConfig::default()
        }
    }

    #[test]
    fn a_request_loads_once_and_returns_the_json_object() {
        let spawner = FakeSpawner::new(vec![(
            ready(),
            vec![
                loaded(DeviceKind::Gpu),
                done(1, "```json\n{\"a\":1}\n```"),
                done(2, "{\"b\":2}"),
            ],
        )]);
        let sent = spawner.sent.clone();
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        assert_eq!(llm.chat(&request()).as_deref(), Ok("{\"a\":1}"));
        assert_eq!(llm.chat(&request()).as_deref(), Ok("{\"b\":2}"));
        let sent = sent.lock().expect("sent").clone();
        assert!(matches!(
            sent[0],
            Request::Load {
                gpu: GpuPolicy::Auto,
                ..
            }
        ));
        match &sent[1] {
            Request::Generate {
                messages,
                json_schema,
                sampling,
                ..
            } => {
                assert_eq!(messages[0], Message::system("sistema"));
                assert_eq!(messages[1], Message::user("datos"));
                assert_eq!(json_schema.as_ref(), Some(&json!({"type": "object"})));
                assert_eq!(sampling.temperature, 0.0);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(sent.len(), 3, "loaded only once");
        let load = llm.last_load().expect("load");
        assert_eq!(load.device, DeviceKind::Gpu);
        assert_eq!(load.device_label(), "Tarjeta gráfica (RTX)");
        assert_eq!(llm.history().len(), 2);
        assert_eq!(llm.context_length("x"), Some(16_384));
    }

    #[test]
    fn a_gpu_crash_restarts_on_the_cpu_and_retries_once() {
        let spawner = FakeSpawner::new(vec![
            // GPU: loads, then dies while generating.
            (
                ready(),
                vec![loaded(DeviceKind::Gpu), Script::Reply(vec![Received::Gone])],
            ),
            // CPU: works.
            (
                ready(),
                vec![loaded(DeviceKind::Cpu), done(2, "{\"ok\":true}")],
            ),
        ]);
        let spawned = spawner.spawned.clone();
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        assert_eq!(llm.chat(&request()).as_deref(), Ok("{\"ok\":true}"));
        assert_eq!(*spawned.lock().expect("spawned"), vec![false, true]);
        let load = llm.last_load().expect("load");
        assert_eq!(load.device, DeviceKind::Cpu);
        assert!(load.fell_back_to_cpu);
    }

    #[test]
    fn a_crash_on_the_cpu_is_reported_not_retried_forever() {
        let spawner = FakeSpawner::new(vec![(
            ready(),
            vec![loaded(DeviceKind::Cpu), Script::Reply(vec![Received::Gone])],
        )]);
        let spawned = spawner.spawned.clone();
        let cfg = EmbeddedConfig {
            force_cpu: true,
            ..config()
        };
        let llm = EmbeddedLlama::with_spawner(cfg, Box::new(spawner));
        assert!(matches!(llm.chat(&request()), Err(LlmError::Embedded(_))));
        assert_eq!(*spawned.lock().expect("spawned"), vec![true]);
    }

    #[test]
    fn a_silent_sidecar_is_killed_instead_of_waited_on() {
        let spawner = FakeSpawner::new(vec![
            (
                ready(),
                vec![loaded(DeviceKind::Gpu), Script::Reply(vec![])],
            ),
            (
                ready(),
                vec![loaded(DeviceKind::Cpu), Script::Reply(vec![])],
            ),
        ]);
        let killed = spawner.killed.clone();
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        let start = Instant::now();
        assert!(matches!(llm.chat(&request()), Err(LlmError::Embedded(_))));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(*killed.lock().expect("killed") >= 2);
    }

    #[test]
    fn a_sidecar_of_another_version_is_refused() {
        let wrong = Some(Received::Message(Response::Ready {
            protocol: PROTOCOL_VERSION + 1,
            version: "x".into(),
            devices: vec![],
        }));
        let spawner = FakeSpawner::new(vec![(wrong, vec![])]);
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        match llm.chat(&request()) {
            Err(LlmError::Embedded(m)) => assert!(m.contains("versión"), "{m}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_missing_model_file_is_a_clear_error_not_a_cpu_retry() {
        let failed = Script::Reply(vec![Received::Message(Response::Error {
            id: None,
            code: ErrorCode::LoadFailed,
            message: "not found".into(),
        })]);
        let spawner = FakeSpawner::new(vec![(ready(), vec![failed])]);
        let spawned = spawner.spawned.clone();
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        match llm.chat(&request()) {
            Err(LlmError::Embedded(m)) => assert!(m.contains("descargado"), "{m}"),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(spawned.lock().expect("spawned").len(), 1);
    }

    #[test]
    fn generation_errors_keep_the_sidecar_and_explain_the_cause() {
        let overflow = Script::Reply(vec![Received::Message(Response::Error {
            id: Some(1),
            code: ErrorCode::ContextOverflow,
            message: "too long".into(),
        })]);
        let spawner = FakeSpawner::new(vec![(
            ready(),
            vec![loaded(DeviceKind::Gpu), overflow, done(2, "{}")],
        )]);
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        match llm.chat(&request()) {
            Err(LlmError::Embedded(m)) => assert!(m.contains("contexto"), "{m}"),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(llm.chat(&request()).as_deref(), Ok("{}"));
    }

    #[test]
    fn a_missing_sidecar_is_reported_in_plain_spanish() {
        let cfg = EmbeddedConfig {
            sidecar: Some(PathBuf::from("/nonexistent/scrivano-llm")),
            ..config()
        };
        let llm = EmbeddedLlama::new(cfg);
        match llm.chat(&request()) {
            Err(LlmError::Embedded(m)) => assert!(m.contains("No se encontró"), "{m}"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn release_shuts_the_sidecar_down_and_the_next_request_restarts_it() {
        let spawner = FakeSpawner::new(vec![
            (ready(), vec![loaded(DeviceKind::Gpu), done(1, "{}")]),
            (ready(), vec![loaded(DeviceKind::Gpu), done(2, "{}")]),
        ]);
        let (spawned, sent) = (spawner.spawned.clone(), spawner.sent.clone());
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        assert!(llm.chat(&request()).is_ok());
        llm.release();
        assert!(sent.lock().expect("sent").contains(&Request::Shutdown));
        assert!(llm.chat(&request()).is_ok());
        assert_eq!(spawned.lock().expect("spawned").len(), 2);
    }

    #[cfg(unix)]
    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-scrivano-llm");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    #[cfg(unix)]
    #[test]
    fn the_engine_probe_reads_the_ready_line_and_ignores_noise() {
        let dir = tempfile::tempdir().expect("tmp");
        let ready = to_line(&Response::Ready {
            protocol: PROTOCOL_VERSION,
            version: "2.0.0".into(),
            devices: Vec::new(),
        })
        .expect("line");
        let ok = script(
            dir.path(),
            &format!("echo 'ggml noise'\necho '{}'", ready.trim()),
        );
        assert_eq!(
            probe_engine(&ok, true, Duration::from_secs(5)),
            Some(Vec::new())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_silent_or_missing_engine_is_reported_without_hanging() {
        let dir = tempfile::tempdir().expect("tmp");
        let silent = script(dir.path(), "sleep 30");
        let start = Instant::now();
        assert_eq!(
            probe_engine(&silent, false, Duration::from_millis(300)),
            None
        );
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(
            probe_engine(&dir.path().join("missing"), false, Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn settings_choose_context_time_limit_and_cpu() {
        let mut settings = crate::audio_devices::AppSettings::default();
        let cfg = EmbeddedConfig::from_settings(&settings, PathBuf::from("/m.gguf"));
        assert_eq!(cfg.n_ctx, DEFAULT_CONTEXT);
        assert!(!cfg.force_cpu);
        assert_eq!(cfg.request_timeout, Duration::from_secs(600));
        settings.ollama_context = 8192;
        settings.embedded_cpu_only = true;
        settings.ollama_timeout_secs = 120;
        let cfg = EmbeddedConfig::from_settings(&settings, PathBuf::from("/m.gguf"));
        assert_eq!(cfg.n_ctx, 8192);
        assert!(cfg.force_cpu);
        assert_eq!(cfg.request_timeout, Duration::from_secs(120));
        assert_eq!(cfg.model_path, PathBuf::from("/m.gguf"));
    }

    #[test]
    fn speeds_read_in_plain_words() {
        assert!(speed_verdict(40.0).starts_with("Muy rápida"));
        assert!(speed_verdict(12.0).starts_with("Rápida"));
        assert!(speed_verdict(5.0).starts_with("Aceptable"));
        assert!(speed_verdict(1.0).starts_with("Lenta"));
    }

    #[test]
    fn the_speed_is_measured_after_a_warm_up() {
        // The first generation on a graphics card also compiles its shaders.
        let slow_first = Script::Reply(vec![Received::Message(Response::Done {
            id: 1,
            text: "Hola".into(),
            finish: Finish::Length,
            stats: GenerationStats {
                prompt_tokens: 10,
                prompt_ms: 9000,
                generated_tokens: 4,
                generation_ms: 4000,
            },
        })]);
        let spawner = FakeSpawner::new(vec![(
            ready(),
            vec![loaded(DeviceKind::Gpu), slow_first, done(2, "Ana revisa.")],
        )]);
        let sent = spawner.sent.clone();
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        let test = llm.speed_test().expect("speed");
        assert!((test.tokens_per_second - 40.0).abs() < 1e-9);
        assert_eq!(test.text, "Ana revisa.");
        let generates = sent
            .lock()
            .expect("sent")
            .iter()
            .filter(|r| matches!(r, Request::Generate { .. }))
            .count();
        assert_eq!(generates, 2);
    }

    #[test]
    fn free_text_generation_is_trimmed_and_measured() {
        let spawner = FakeSpawner::new(vec![(
            ready(),
            vec![
                loaded(DeviceKind::Mixed),
                done(1, "warm-up"),
                done(2, "  Ana revisa el jueves.  "),
            ],
        )]);
        let llm = EmbeddedLlama::with_spawner(config(), Box::new(spawner));
        let test = llm.speed_test().expect("speed");
        assert_eq!(test.text, "Ana revisa el jueves.");
        assert!((test.tokens_per_second - 40.0).abs() < 1e-9);
        assert_eq!(test.verdict(), speed_verdict(40.0));
        assert_eq!(
            test.load.expect("load").device_label(),
            "Tarjeta gráfica (RTX) y procesador"
        );
    }
}
