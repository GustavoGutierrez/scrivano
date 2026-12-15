//! Environment checks ("Estado y ayuda"): can Scrivano record, transcribe and save here?
//!
//! The logic is pure: [`run_checks`] turns what a [`HealthProbe`] observed into a list of
//! [`Check`]s with a plain-Spanish title, an explanation and a fix. The real probe
//! ([`SystemProbe`]) runs external programs with timeouts and must be called off the UI
//! thread. Tests use fake probes.
//!
//! ## Simulating states (`SCRIVANO_FAKE_HEALTH`)
//!
//! For visual checks without touching the real system, set `SCRIVANO_FAKE_HEALTH` to a
//! comma-separated list of flags. Any value replaces the real probe with [`FakeProbe`]
//! (everything fine, as if installed as a snap) and then applies the flags:
//!
//! | Flag | Effect |
//! |---|---|
//! | `ok` | No problem (use alone) |
//! | `no-snap` | Not running inside a snap |
//! | `no-audio-record`, `no-pulseaudio`, `no-audio-playback`, `no-home`, `no-removable-media` | That snap permission is not connected |
//! | `unknown-plugs` | `snapctl` is not available |
//! | `no-audio-server` | The sound service does not answer |
//! | `no-mic`, `no-output` | No microphone / no output found |
//! | `no-model`, `bad-model` | The Whisper model is missing / damaged |
//! | `low-disk`, `read-only` | Little free space / recordings folder not writable |
//! | `no-ollama`, `ollama-no-models` | Ollama missing / without models |
//! | `no-ai-engine`, `ai-engine-fails`, `ai-cpu` | integrated AI engine missing / not starting / CPU only |
//! | `no-launcher` | Every "open permissions" strategy fails (shows the manual steps) |
//!
//! With a fake probe, "Abrir permisos de Scrivano" never starts real programs.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::audio::CaptureFailure;
use crate::audio_devices::{probe_audio, AudioDevice, AudioProbe};
use crate::process_util::run_with_timeout;
use crate::transcription::WhisperBackend;

/// Environment variable that replaces the real probe with [`FakeProbe`].
pub const FAKE_HEALTH_ENV: &str = "SCRIVANO_FAKE_HEALTH";

/// Below this much free space the storage check warns.
pub const LOW_DISK_BYTES: u64 = 2_000_000_000;

/// Disk use of one hour of recording: two 48 kHz 16-bit mono tracks (microphone and
/// system), 48 000 × 2 bytes × 2 tracks × 3600 s ≈ 691 MB (spec §4.6).
pub const BYTES_PER_RECORDING_HOUR: u64 = 48_000 * 2 * 2 * 3600;

/// Smallest file that can be a usable Whisper model (the tiny model is ~75 MB).
const MIN_MODEL_BYTES: u64 = 1_000_000;

/// Magic bytes at the start of a whisper.cpp GGML model ("ggml" as a little-endian u32).
const GGML_MAGIC: [u8; 4] = *b"lmgg";

/// Longest wait for `snapctl` and `df`.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

// ── Model ────────────────────────────────────────────────────────────────────

/// Result of one check. State is always shown with text and an icon, never colour alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Warning,
    Missing,
    /// Could not be checked (e.g. `snapctl` unavailable).
    Unknown,
}

/// Section of the "Estado y ayuda" list a check belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckGroup {
    Permissions,
    Sound,
    Transcription,
    Storage,
    Ai,
    /// Browser extension (only shown while the integration is turned on).
    Browser,
}

impl CheckGroup {
    pub const ALL: [CheckGroup; 6] = [
        CheckGroup::Permissions,
        CheckGroup::Sound,
        CheckGroup::Transcription,
        CheckGroup::Storage,
        CheckGroup::Ai,
        CheckGroup::Browser,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CheckGroup::Permissions => tr!(es: "Permisos", en: "Permissions"),
            CheckGroup::Sound => tr!(es: "Sonido", en: "Sound"),
            CheckGroup::Transcription => tr!(es: "Transcripción", en: "Transcription"),
            CheckGroup::Storage => tr!(es: "Almacenamiento", en: "Storage"),
            CheckGroup::Ai => tr!(es: "IA opcional", en: "Optional AI"),
            CheckGroup::Browser => tr!(
                es: "Integración con el navegador",
                en: "Browser integration"
            ),
        }
    }
}

/// Which check a [`Check`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckId {
    /// A snap permission (plug name).
    Plug(&'static str),
    /// Not running as a snap: no permissions to check.
    NotSnap,
    AudioServer,
    Microphone,
    Output,
    Model,
    Backend,
    Storage,
    Ollama,
    /// The integrated AI or the local OpenAI-compatible server.
    Ai,
    /// Where API keys and sign-in sessions are kept (remote providers only).
    Credentials,
    /// Connection with the browser extension (only while integration is on).
    BrowserBridge,
}

/// What the fix button of a check does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixAction {
    /// Open the desktop's permission page for Scrivano.
    OpenPermissions,
    /// Open the folder where Whisper models go.
    OpenModelsFolder,
    /// Go to Ajustes > Transcripción to download a model.
    DownloadModel,
    /// Open the recordings folder in the file manager.
    OpenRecordingsFolder,
    /// Go to Ajustes → Sistema to choose another recordings folder.
    ChangeRecordingsFolder,
    /// Go to Ajustes → Audio to choose devices.
    ChooseDevices,
    /// Open https://ollama.com/download in the browser.
    OpenOllamaDownload,
    /// Go to Ajustes → IA (download a text model, choose the provider).
    OpenAiSettings,
    /// Go to Ajustes → Sistema → "Integración con el navegador".
    OpenBrowserIntegration,
}

/// One line of the environment report.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub id: CheckId,
    pub group: CheckGroup,
    pub status: CheckStatus,
    /// Short plain-language name ("Micrófono").
    pub title: String,
    /// What it means for the user, in one or two sentences.
    pub detail: String,
    /// Optional checks never count as problems.
    pub optional: bool,
    pub fix: Option<FixAction>,
    /// Technical detail, only shown behind "Ver detalles".
    pub technical: Option<String>,
}

impl Check {
    /// A problem the user should fix (optional checks never are).
    pub fn is_problem(&self) -> bool {
        !self.optional && matches!(self.status, CheckStatus::Missing | CheckStatus::Warning)
    }
}

/// Why recording cannot work right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingBlocker {
    /// A snap permission for sound is not connected.
    Permission,
    /// The sound service does not answer.
    AudioServer,
}

/// All checks plus the devices found while checking.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HealthReport {
    pub checks: Vec<Check>,
    /// Snap instance name when running inside a snap.
    pub snap_name: Option<String>,
    /// Real microphones found (friendly names), for the pickers.
    pub inputs: Vec<AudioDevice>,
    /// Real outputs found (friendly names), for the pickers.
    pub outputs: Vec<AudioDevice>,
    /// Ollama answered (optional feature).
    pub ollama_reachable: bool,
    /// Models installed in Ollama.
    pub ollama_models: Vec<String>,
}

impl HealthReport {
    pub fn get(&self, id: CheckId) -> Option<&Check> {
        self.checks.iter().find(|c| c.id == id)
    }

    pub fn problem_count(&self) -> usize {
        self.checks.iter().filter(|c| c.is_problem()).count()
    }

    /// Plugs that are known to be disconnected, in display order.
    pub fn missing_plugs(&self) -> Vec<&'static str> {
        self.checks
            .iter()
            .filter_map(|c| match c.id {
                CheckId::Plug(plug) if c.status == CheckStatus::Missing => Some(plug),
                _ => None,
            })
            .collect()
    }

    /// Whether a recording would fail, and why (permissions first: they explain the rest).
    pub fn recording_blocker(&self) -> Option<RecordingBlocker> {
        let missing = self.missing_plugs();
        if missing.contains(&"audio-record") || missing.contains(&"pulseaudio") {
            return Some(RecordingBlocker::Permission);
        }
        match self.get(CheckId::AudioServer) {
            Some(check) if check.status == CheckStatus::Missing => {
                Some(RecordingBlocker::AudioServer)
            }
            _ => None,
        }
    }

    /// Checks of one group, in order.
    pub fn group(&self, group: CheckGroup) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(move |c| c.group == group)
    }
}

/// Label of the sidebar indicator for `problems` problems.
pub fn summary_label(problems: usize) -> String {
    match problems {
        0 => tr!(es: "Todo listo", en: "All set").to_string(),
        n => trn!(
            n,
            es: ["Revisa {n} problema", "Revisa {n} problemas"],
            en: ["{n} issue to review", "{n} issues to review"]
        ),
    }
}

/// Plain message for a capture that stopped on its own.
pub fn capture_failure_message(failure: CaptureFailure, saved_audio: bool) -> &'static str {
    match (failure, saved_audio) {
        (CaptureFailure::ServerUnavailable, _) => tr!(
            es: "No se pudo grabar: Scrivano no consigue usar el sonido del equipo. Suele deberse \
             a un permiso que falta.",
            en: "Could not record: Scrivano cannot use this computer's sound. This is usually \
             caused by a missing permission."
        ),
        (CaptureFailure::SourceUnavailable, _) => tr!(
            es: "No se pudo abrir el micrófono elegido. Comprueba que está conectado o elige otro \
             en Ajustes, sección Audio.",
            en: "Could not open the chosen microphone. Check that it is connected or choose \
             another one in Settings, Audio section."
        ),
        (CaptureFailure::Interrupted, true) => tr!(
            es: "La grabación se detuvo porque se perdió el sonido. Se guarda lo grabado hasta \
             ese momento.",
            en: "The recording stopped because the sound was lost. What was recorded up to \
             then is saved."
        ),
        (CaptureFailure::Interrupted, false) => tr!(
            es: "La grabación se detuvo porque se perdió el sonido y no llegó a guardarse nada.",
            en: "The recording stopped because the sound was lost, and nothing was saved."
        ),
    }
}

// ── Snap permissions ─────────────────────────────────────────────────────────

/// A snap permission Scrivano uses. Its texts (in the active language) come from
/// [`PlugSpec::title`], [`PlugSpec::missing`] and [`PlugSpec::settings_label`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlugSpec {
    pub plug: &'static str,
    pub optional: bool,
}

/// Permissions checked inside the snap, most important first.
pub const PLUGS: [PlugSpec; 5] = [
    PlugSpec {
        plug: "audio-record",
        optional: false,
    },
    PlugSpec {
        plug: "pulseaudio",
        optional: false,
    },
    PlugSpec {
        plug: "audio-playback",
        optional: false,
    },
    PlugSpec {
        plug: "home",
        optional: false,
    },
    PlugSpec {
        plug: "removable-media",
        optional: true,
    },
];

impl PlugSpec {
    /// Plain-language name of the permission.
    pub fn title(&self) -> &'static str {
        match self.plug {
            "audio-record" => tr!(es: "Micrófono", en: "Microphone"),
            "pulseaudio" => tr!(es: "Sonido del equipo", en: "Computer sound"),
            "audio-playback" => tr!(es: "Escuchar grabaciones", en: "Play recordings"),
            "home" => tr!(es: "Guardar en tu carpeta personal", en: "Save in your home folder"),
            "removable-media" => {
                tr!(es: "Memorias USB y discos externos", en: "USB drives and external disks")
            }
            other => other,
        }
    }

    /// What the user loses without it.
    pub fn missing(&self) -> &'static str {
        match self.plug {
            "audio-record" => tr!(
                es: "Scrivano no puede usar el micrófono, así que no se oirá tu voz.",
                en: "Scrivano cannot use the microphone, so your voice will not be heard."
            ),
            "pulseaudio" => tr!(
                es: "Scrivano no puede grabar lo que suena en el equipo (la otra persona en una \
                  videollamada) ni ver tus dispositivos de sonido.",
                en: "Scrivano cannot record what plays on this computer (the other person in a \
                  video call) or see your sound devices."
            ),
            "audio-playback" => tr!(
                es: "No podrás escuchar tus grabaciones dentro de Scrivano.",
                en: "You will not be able to play your recordings in Scrivano."
            ),
            "home" => tr!(
                es: "Scrivano no puede guardar las grabaciones en tu carpeta personal.",
                en: "Scrivano cannot save recordings in your home folder."
            ),
            "removable-media" => tr!(
                es: "Opcional: solo hace falta si guardas grabaciones en una memoria USB o un \
                  disco externo.",
                en: "Optional: only needed if you save recordings on a USB drive or an \
                  external disk."
            ),
            _ => "",
        }
    }

    /// Name of the switch in Settings → Apps → Scrivano (GNOME, in the active language).
    pub fn settings_label(&self) -> &'static str {
        match self.plug {
            "audio-record" => tr!(es: "Grabar sonidos", en: "Record audio"),
            "pulseaudio" => tr!(es: "Reproducir y grabar sonidos", en: "Play and record audio"),
            "audio-playback" => tr!(es: "Reproducir sonidos", en: "Play audio"),
            "home" => tr!(
                es: "Acceder a archivos en su carpeta personal",
                en: "Access files in your home folder"
            ),
            // GNOME shows this one in English in both languages.
            "removable-media" => "Read/write files on removable storage devices",
            other => other,
        }
    }
}

/// A UI name quoted the way the active language does: «Aplicaciones» / "Apps".
pub fn quoted(name: &str) -> String {
    trf!(es: "«{name}»", en: "\"{name}\"")
}

/// Spec of `plug`, if Scrivano uses it.
pub fn plug_spec(plug: &str) -> Option<&'static PlugSpec> {
    PLUGS.iter().find(|spec| spec.plug == plug)
}

/// Terminal command that connects `plugs` (for advanced users, behind "Ver detalles").
pub fn connect_command(snap_name: &str, plugs: &[&str]) -> String {
    plugs
        .iter()
        .map(|plug| format!("sudo snap connect {}:{}", snap_name, plug))
        .collect::<Vec<_>>()
        .join(" && ")
}

// ── Pure helpers ─────────────────────────────────────────────────────────────

/// Hours of recording that fit in `free_bytes` (see [`BYTES_PER_RECORDING_HOUR`]).
pub fn recording_hours_that_fit(free_bytes: u64) -> f64 {
    free_bytes as f64 / BYTES_PER_RECORDING_HOUR as f64
}

/// "menos de 1 hora", "alrededor de 1 hora", "unas 2,5 horas", "unas 170 horas"
/// ("less than 1 hour", "about 1 hour", "about 2.5 hours" in English).
pub fn format_hours(hours: f64) -> String {
    if !hours.is_finite() || hours < 1.0 {
        tr!(es: "menos de 1 hora", en: "less than 1 hour").to_string()
    } else if hours < 10.0 {
        let rounded = (hours * 10.0).floor() / 10.0;
        if rounded == 1.0 {
            tr!(es: "alrededor de 1 hora", en: "about 1 hour").to_string()
        } else {
            let decimals = if rounded.fract() == 0.0 { 0 } else { 1 };
            let n = crate::i18n::format_decimal(crate::i18n::lang(), rounded, decimals);
            trf!(es: "unas {n} horas", en: "about {n} hours")
        }
    } else {
        let n = hours.floor() as u64;
        trf!(es: "unas {n} horas", en: "about {n} hours")
    }
}

/// Sizes with the language's decimal separator: "850 KB", "514 MB", "1,2 GB" (es) or
/// "1.2 GB" (en), "120 GB".
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        let gb = b / GB;
        if gb < 10.0 {
            format!(
                "{} GB",
                crate::i18n::format_decimal(crate::i18n::lang(), gb, 1)
            )
        } else {
            format!("{} GB", gb.round() as u64)
        }
    } else if b >= MB {
        format!("{} MB", (b / MB).round() as u64)
    } else {
        format!("{} KB", (b / KB).ceil() as u64)
    }
}

/// Free bytes from `df -Pk <path>` (second line, fourth column in KiB).
pub fn parse_df_available(output: &str) -> Option<u64> {
    let line = output.lines().nth(1)?;
    let kib: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    kib.checked_mul(1024)
}

/// Free bytes where `folder` lives (`df`, with a timeout). Blocks briefly: call it off
/// the UI thread.
pub fn free_space(folder: &Path) -> Option<u64> {
    let target = folder.to_string_lossy();
    run_with_timeout("df", &["-Pk", target.as_ref()], PROBE_TIMEOUT)
        .ok()
        .filter(|out| out.success())
        .and_then(|out| parse_df_available(&out.stdout))
}

/// "Espacio libre: 120 GB (unas 173 horas de grabación)".
pub fn free_space_label(free_bytes: u64) -> String {
    let size = format_bytes(free_bytes);
    let hours = format_hours(recording_hours_that_fit(free_bytes));
    trf!(
        es: "Espacio libre: {size} ({hours} de grabación)",
        en: "Free space: {size} ({hours} of recording)"
    )
}

/// Whether `header` starts like a whisper.cpp GGML model.
pub fn is_ggml_header(header: &[u8]) -> bool {
    header.len() >= GGML_MAGIC.len() && header[..GGML_MAGIC.len()] == GGML_MAGIC
}

// ── Probes ───────────────────────────────────────────────────────────────────

/// What the storage probe found about the recordings folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageProbe {
    pub writable: bool,
    pub free_bytes: Option<u64>,
}

/// What the Ollama probe found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OllamaProbe {
    pub reachable: bool,
    pub models: Vec<String>,
}

/// What starting the integrated AI engine (`scrivano-llm --probe`) found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EngineProbe {
    /// Where the engine is (`None` = not found).
    pub path: Option<PathBuf>,
    /// It started and answered.
    pub started: bool,
    /// The graphics card it would use (`None` = the processor).
    pub gpu: Option<String>,
}

/// The AI the person chose, for its check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiTarget {
    Embedded {
        /// Name of the chosen model ("Qwen 3.5 4B").
        model: String,
        installed: bool,
        cpu_only: bool,
    },
    Ollama,
    OpenAiCompatible {
        host: String,
        port: u16,
        model: String,
    },
    /// A provider outside this computer (remote server, OpenRouter, ChatGPT plan).
    /// Not contacted by the checks: only its configuration is checked.
    Remote {
        /// Provider name ("OpenRouter").
        provider: String,
        /// Where the text goes (`https://openrouter.ai/api/v1`).
        destination: String,
        model: String,
        /// Address confirmed, key or session present.
        configured: bool,
    },
}

/// Where secrets would be stored, as the probe sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialProbe {
    /// The desktop keyring answers.
    Keyring,
    /// The keyring does not answer: a `0600` file is used instead.
    File,
}

/// Size and first bytes of the model file (`None` when it does not exist).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFileProbe {
    pub size: u64,
    pub header: [u8; 4],
}

/// Observations the checks are built from. Implementations may block (with timeouts);
/// call them off the UI thread.
pub trait HealthProbe {
    /// Snap instance name when running inside a snap.
    fn snap_name(&self) -> Option<String>;
    /// `Some(true)` connected, `Some(false)` disconnected, `None` unknown.
    fn plug_connected(&self, plug: &str) -> Option<bool>;
    fn audio(&self) -> AudioProbe;
    fn model_file(&self, path: &Path) -> Option<ModelFileProbe>;
    fn storage(&self, folder: &Path) -> StorageProbe;
    fn ollama(&self, host: &str, port: u16) -> OllamaProbe;
    /// Starts the integrated AI engine without a model.
    fn ai_engine(&self, _cpu_only: bool) -> EngineProbe {
        EngineProbe::default()
    }
    /// A local OpenAI-compatible server answers `/v1/models`.
    fn openai_server(&self, _host: &str, _port: u16) -> bool {
        false
    }
    /// Whether the desktop keyring can keep API keys.
    fn credential_store(&self) -> CredentialProbe {
        CredentialProbe::File
    }
}

/// Settings and app state the checks need.
#[derive(Debug, Clone, PartialEq)]
pub struct HealthConfig {
    pub recordings_folder: PathBuf,
    pub model_path: PathBuf,
    /// The last attempt to load the model failed.
    pub model_failed: bool,
    /// Where the loaded model runs (`None` while it is not in memory: it loads with the
    /// first transcription and leaves memory after a quiet minute).
    pub backend: Option<WhisperBackend>,
    pub ollama_host: String,
    pub ollama_port: u16,
    /// The chosen AI provider.
    pub ai: AiTarget,
    /// Browser integration state; `None` while it is turned off (no check is shown).
    pub bridge: Option<BridgeHealth>,
}

/// Whether the bridge socket is listening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeListenerHealth {
    Listening,
    /// Could not start; technical reason.
    Failed(String),
}

/// Whether browsers know where the native host is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeManifestHealth {
    /// Installed for these browsers.
    Installed(Vec<String>),
    /// A supported browser exists but has no (or an outdated) manifest.
    Missing,
    /// No supported browser profile was found.
    NoBrowser,
    /// Inside a snap the browser folders cannot be read.
    CannotCheck,
}

/// What the browser integration check needs (computed by the app).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeHealth {
    pub listener: BridgeListenerHealth,
    pub manifests: BridgeManifestHealth,
    /// The extension talked to Scrivano during this session.
    pub extension_seen: bool,
}

// ── Evaluation (pure) ────────────────────────────────────────────────────────

/// Runs every check against `probe`.
pub fn run_checks(probe: &dyn HealthProbe, config: &HealthConfig) -> HealthReport {
    let snap_name = probe.snap_name();
    let mut checks = Vec::new();

    match &snap_name {
        Some(_) => {
            for spec in &PLUGS {
                checks.push(plug_check(spec, probe.plug_connected(spec.plug)));
            }
        }
        None => checks.push(Check {
            id: CheckId::NotSnap,
            group: CheckGroup::Permissions,
            status: CheckStatus::Ok,
            title: tr!(es: "Permisos", en: "Permissions").to_string(),
            detail: tr!(
                es: "Scrivano no está instalado como snap: no necesita permisos especiales.",
                en: "Scrivano is not installed as a snap: it needs no special permissions."
            )
            .to_string(),
            optional: false,
            fix: None,
            technical: None,
        }),
    }

    let audio = probe.audio();
    checks.extend(audio_checks(&audio, snap_name.is_some()));
    checks.extend(model_checks(probe.model_file(&config.model_path), config));
    checks.push(storage_check(
        probe.storage(&config.recordings_folder),
        &config.recordings_folder,
    ));
    let ollama = probe.ollama(&config.ollama_host, config.ollama_port);
    match &config.ai {
        AiTarget::Ollama => checks.push(ollama_check(&ollama, config)),
        AiTarget::Embedded {
            model,
            installed,
            cpu_only,
        } => {
            // The engine is only started when there is a model to run.
            let engine = if *installed {
                probe.ai_engine(*cpu_only)
            } else {
                EngineProbe::default()
            };
            checks.push(embedded_check(model, *installed, *cpu_only, &engine));
        }
        AiTarget::OpenAiCompatible { host, port, model } => {
            let reachable = probe.openai_server(host, *port);
            checks.push(server_check(host, *port, model, reachable));
        }
        AiTarget::Remote {
            provider,
            destination,
            model,
            configured,
        } => {
            checks.push(remote_check(provider, destination, model, *configured));
            let plug = snap_name
                .as_ref()
                .and_then(|_| probe.plug_connected(KEYRING_PLUG));
            checks.push(credentials_check(probe.credential_store(), plug));
        }
    }

    if let Some(bridge) = &config.bridge {
        checks.push(bridge_check(bridge));
    }

    HealthReport {
        checks,
        snap_name,
        inputs: audio.inputs,
        outputs: audio.outputs,
        ollama_reachable: ollama.reachable,
        ollama_models: ollama.models,
    }
}

fn plug_check(spec: &PlugSpec, connected: Option<bool>) -> Check {
    let (status, detail) = match connected {
        Some(true) => (
            CheckStatus::Ok,
            tr!(es: "Permiso concedido.", en: "Permission granted.").to_string(),
        ),
        Some(false) if spec.optional => (CheckStatus::Warning, spec.missing().to_string()),
        Some(false) => (CheckStatus::Missing, spec.missing().to_string()),
        None => (
            CheckStatus::Unknown,
            tr!(
                es: "No se pudo comprobar este permiso.",
                en: "This permission could not be checked."
            )
            .to_string(),
        ),
    };
    Check {
        id: CheckId::Plug(spec.plug),
        group: CheckGroup::Permissions,
        status,
        title: spec.title().to_string(),
        detail,
        optional: spec.optional,
        fix: (connected == Some(false)).then_some(FixAction::OpenPermissions),
        technical: Some({
            let plug = quoted(spec.plug);
            let state = match connected {
                Some(true) => tr!(es: "conectada", en: "connected"),
                Some(false) => tr!(es: "desconectada", en: "disconnected"),
                None => tr!(
                    es: "estado desconocido (snapctl no disponible)",
                    en: "unknown state (snapctl not available)"
                ),
            };
            trf!(es: "Interfaz snap {plug}: {state}", en: "Snap interface {plug}: {state}")
        }),
    }
}

/// Title of the microphone device check (distinct from the "Micrófono" permission).
fn microphone_title() -> &'static str {
    tr!(es: "Micrófono disponible", en: "Microphone available")
}

/// Title of the output device check.
fn output_title() -> &'static str {
    tr!(es: "Altavoces o auriculares", en: "Speakers or headphones")
}

/// Title of the sound service check.
fn audio_server_title() -> &'static str {
    tr!(es: "Servicio de sonido", en: "Sound service")
}

fn audio_checks(audio: &AudioProbe, in_snap: bool) -> Vec<Check> {
    let mut checks = Vec::new();
    if !audio.server_reachable {
        checks.push(Check {
            id: CheckId::AudioServer,
            group: CheckGroup::Sound,
            status: CheckStatus::Missing,
            title: audio_server_title().to_string(),
            detail: if in_snap {
                tr!(
                    es: "Scrivano no consigue comunicarse con el sonido del equipo. Suele \
                         deberse a un permiso que falta.",
                    en: "Scrivano cannot reach this computer's sound. This is usually caused by \
                 a missing permission."
                )
                .to_string()
            } else {
                tr!(
                    es: "Scrivano no consigue comunicarse con el sonido del equipo. Prueba a \
                 reiniciar la sesión.",
                    en: "Scrivano cannot reach this computer's sound. Try logging out and \
                 back in."
                )
                .to_string()
            },
            optional: false,
            fix: in_snap.then_some(FixAction::OpenPermissions),
            technical: Some(
                tr!(
                    es: "`pactl info` falló o no respondió a tiempo.",
                    en: "`pactl info` failed or did not answer in time."
                )
                .to_string(),
            ),
        });
        for (id, title) in [
            (CheckId::Microphone, microphone_title()),
            (CheckId::Output, output_title()),
        ] {
            checks.push(Check {
                id,
                group: CheckGroup::Sound,
                status: CheckStatus::Unknown,
                title: title.to_string(),
                detail: tr!(
                    es: "No se pudo comprobar porque el sonido del equipo no responde.",
                    en: "Could not be checked because this computer's sound does not answer."
                )
                .to_string(),
                optional: false,
                fix: None,
                technical: None,
            });
        }
        return checks;
    }

    checks.push(Check {
        id: CheckId::AudioServer,
        group: CheckGroup::Sound,
        status: CheckStatus::Ok,
        title: audio_server_title().to_string(),
        detail: tr!(
            es: "El sonido del equipo responde.",
            en: "This computer's sound answers."
        )
        .to_string(),
        optional: false,
        fix: None,
        technical: None,
    });
    checks.push(device_check(
        CheckId::Microphone,
        microphone_title(),
        &audio.inputs,
        tr!(
            es: "No se encontró ningún micrófono. Conecta uno (o unos auriculares con micrófono) y \
         comprueba de nuevo.",
            en: "No microphone was found. Connect one (or a headset with a microphone) and \
         check again."
        ),
    ));
    checks.push(device_check(
        CheckId::Output,
        output_title(),
        &audio.outputs,
        tr!(
            es: "No se encontraron altavoces ni auriculares. Sin ellos no se puede grabar \
                 el sonido del equipo.",
            en: "No speakers or headphones were found. Without them, this computer's sound \
         cannot be recorded."
        ),
    ));
    checks
}

fn device_check(id: CheckId, title: &str, devices: &[AudioDevice], missing: &str) -> Check {
    let (status, detail, fix) = match devices {
        [] => (CheckStatus::Missing, missing.to_string(), None),
        [only] => {
            let name = quoted(&only.name);
            (
                CheckStatus::Ok,
                trf!(es: "Se encontró {name}.", en: "Found {name}."),
                Some(FixAction::ChooseDevices),
            )
        }
        [first, rest @ ..] => {
            let count = rest.len() + 1;
            let name = quoted(&first.name);
            (
                CheckStatus::Ok,
                trf!(
                    es: "Se encontraron {count}: {name} y otros.",
                    en: "Found {count}: {name} and others."
                ),
                Some(FixAction::ChooseDevices),
            )
        }
    };
    Check {
        id,
        group: CheckGroup::Sound,
        status,
        title: title.to_string(),
        detail,
        optional: false,
        fix,
        technical: (!devices.is_empty()).then(|| {
            devices
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }),
    }
}

fn model_checks(file: Option<ModelFileProbe>, config: &HealthConfig) -> Vec<Check> {
    let model_present = file.is_some();
    let name = config
        .model_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| tr!(es: "modelo", en: "model").to_string());
    let technical = Some(config.model_path.display().to_string());
    let base = Check {
        id: CheckId::Model,
        group: CheckGroup::Transcription,
        status: CheckStatus::Ok,
        title: tr!(es: "Modelo de transcripción", en: "Transcription model").to_string(),
        detail: String::new(),
        optional: false,
        fix: None,
        technical,
    };
    let size =
        format_bytes(crate::models::catalog::recommended(crate::models::ModelKind::Speech).bytes);
    let download = trf!(
        es: "Descárgalo en Ajustes > Transcripción ({size}, una sola vez).",
        en: "Download it in Settings > Transcription ({size}, only once)."
    );
    let model = match file {
        None => Check {
            status: CheckStatus::Missing,
            detail: trf!(
                es: "Falta el modelo que convierte la voz en texto. Scrivano puede grabar, pero \
                 no transcribir. {download}",
                en: "The model that turns speech into text is missing. Scrivano can record, \
                 but not transcribe. {download}"
            ),
            fix: Some(FixAction::DownloadModel),
            ..base
        },
        Some(f) if f.size < MIN_MODEL_BYTES || !is_ggml_header(&f.header) => Check {
            status: CheckStatus::Warning,
            detail: {
                let file = quoted(&name);
                trf!(
                    es: "El archivo {file} no parece un modelo válido (puede estar incompleto). \
                     {download}",
                    en: "The file {file} does not look like a valid model (it may be \
                     incomplete). {download}"
                )
            },
            fix: Some(FixAction::DownloadModel),
            ..base
        },
        Some(_) if config.model_failed => Check {
            status: CheckStatus::Warning,
            detail: {
                let model = quoted(&name);
                trf!(
                    es: "El modelo {model} no se pudo cargar. Elige otro o vuelve a descargarlo \
                     en Ajustes > Transcripción.",
                    en: "The model {model} could not be loaded. Choose another one or download \
                     it again in Settings > Transcription."
                )
            },
            fix: Some(FixAction::DownloadModel),
            ..base
        },
        Some(f) => Check {
            detail: {
                let size = format_bytes(f.size);
                trf!(es: "Listo: {name} ({size}).", en: "Ready: {name} ({size}).")
            },
            ..base
        },
    };

    let backend = Check {
        id: CheckId::Backend,
        group: CheckGroup::Transcription,
        status: if config.backend.is_some() {
            CheckStatus::Ok
        } else {
            CheckStatus::Unknown
        },
        title: tr!(es: "Velocidad de transcripción", en: "Transcription speed").to_string(),
        detail: match config.backend {
            None if config.model_failed || !model_present => tr!(
                es: "Se sabrá cuando haya un modelo listo.",
                en: "Known once a model is ready."
            ),
            None => tr!(
                es: "Se sabrá en la primera transcripción: Scrivano elige entonces lo más \
                     rápido de tu equipo.",
                en: "Known at the first transcription: Scrivano then picks the fastest \
                     option on your computer."
            ),
            Some(WhisperBackend::Cuda | WhisperBackend::Vulkan) => tr!(
                es: "Usa la tarjeta gráfica: la transcripción es más rápida.",
                en: "Uses the graphics card: transcription is faster."
            ),
            Some(WhisperBackend::Cpu) => tr!(
                es: "Usa el procesador. Funciona en cualquier equipo; tarda algo más.",
                en: "Uses the processor. Works on any computer; takes a bit longer."
            ),
        }
        .to_string(),
        optional: false,
        fix: None,
        technical: config.backend.map(|b| {
            let backend = b.label();
            trf!(es: "Backend de Whisper: {backend}", en: "Whisper backend: {backend}")
        }),
    };
    vec![model, backend]
}

fn storage_check(storage: StorageProbe, folder: &Path) -> Check {
    let base = Check {
        id: CheckId::Storage,
        group: CheckGroup::Storage,
        status: CheckStatus::Ok,
        title: tr!(es: "Espacio para grabaciones", en: "Space for recordings").to_string(),
        detail: String::new(),
        optional: false,
        fix: Some(FixAction::OpenRecordingsFolder),
        technical: Some(folder.display().to_string()),
    };
    if !storage.writable {
        return Check {
            status: CheckStatus::Missing,
            detail: tr!(
                es: "No se puede guardar en la carpeta de grabaciones. Elige otra carpeta en \
                     Ajustes.",
                en: "Cannot save in the recordings folder. Choose another folder in Settings."
            )
            .to_string(),
            fix: Some(FixAction::ChangeRecordingsFolder),
            ..base
        };
    }
    match storage.free_bytes {
        None => Check {
            status: CheckStatus::Unknown,
            detail: tr!(
                es: "Se puede guardar, pero no se pudo saber cuánto espacio queda.",
                en: "Saving works, but the free space could not be measured."
            )
            .to_string(),
            ..base
        },
        Some(free) => {
            let hours = format_hours(recording_hours_that_fit(free));
            let size = format_bytes(free);
            if free < LOW_DISK_BYTES {
                Check {
                    status: CheckStatus::Warning,
                    detail: trf!(
                        es: "Queda poco espacio: {size} libres, {hours} de grabación. Libera \
                         espacio o elige otra carpeta.",
                        en: "Low on space: {size} free, {hours} of recording. Free up space or \
                         choose another folder."
                    ),
                    ..base
                }
            } else {
                Check {
                    detail: trf!(
                        es: "Hay {size} libres: caben {hours} de grabación.",
                        en: "{size} free: room for {hours} of recording."
                    ),
                    ..base
                }
            }
        }
    }
}

fn ollama_check(ollama: &OllamaProbe, config: &HealthConfig) -> Check {
    let base = Check {
        id: CheckId::Ollama,
        group: CheckGroup::Ai,
        status: CheckStatus::Ok,
        title: tr!(es: "IA local (Ollama)", en: "Local AI (Ollama)").to_string(),
        detail: String::new(),
        optional: true,
        fix: None,
        technical: Some(format!(
            "http://{}:{}",
            config.ollama_host, config.ollama_port
        )),
    };
    match (ollama.reachable, ollama.models.len()) {
        (false, _) => Check {
            status: CheckStatus::Missing,
            detail: tr!(
                es: "No está instalado o no está en marcha. Es opcional: sirve para mejorar \
                     el texto y crear resúmenes con IA, sin salir de tu equipo.",
                en: "Not installed or not running. It is optional: it improves the text and \
                     writes AI summaries without leaving your computer."
            )
            .to_string(),
            fix: Some(FixAction::OpenOllamaDownload),
            ..base
        },
        (true, 0) => Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "Ollama funciona, pero no tiene modelos. Instala uno (por ejemplo, \
                     llama3.2) para crear resúmenes.",
                en: "Ollama works, but has no models. Install one (for example, llama3.2) to \
                     write summaries."
            )
            .to_string(),
            fix: Some(FixAction::OpenOllamaDownload),
            ..base
        },
        (true, n) => Check {
            detail: trn!(
                n,
                es: ["Funciona con {n} modelo instalado.", "Funciona con {n} modelos instalados."],
                en: ["Works with {n} installed model.", "Works with {n} installed models."]
            ),
            ..base
        },
    }
}

fn embedded_check(model: &str, installed: bool, cpu_only: bool, engine: &EngineProbe) -> Check {
    let base = Check {
        id: CheckId::Ai,
        group: CheckGroup::Ai,
        status: CheckStatus::Ok,
        title: tr!(es: "IA integrada", en: "Integrated AI").to_string(),
        detail: String::new(),
        optional: true,
        fix: None,
        technical: engine.path.as_ref().map(|p| p.display().to_string()),
    };
    if !installed {
        return Check {
            status: CheckStatus::Missing,
            detail: {
                let model = quoted(model);
                trf!(
                    es: "Falta descargar el modelo {model}. Es opcional: sirve para crear \
                     resúmenes, tareas y decisiones sin salir de tu equipo.",
                    en: "The model {model} still needs to be downloaded. It is optional: it \
                     writes summaries, tasks and decisions without leaving your computer."
                )
            },
            fix: Some(FixAction::OpenAiSettings),
            ..base
        };
    }
    if engine.path.is_none() {
        return Check {
            status: CheckStatus::Missing,
            detail: tr!(
                es: "Falta el motor de la IA integrada en esta instalación. Reinstala \
                     Scrivano o elige otro proveedor en Ajustes → IA.",
                en: "This installation is missing the integrated AI engine. Reinstall \
                     Scrivano or choose another provider in Settings > AI."
            )
            .to_string(),
            fix: Some(FixAction::OpenAiSettings),
            ..base
        };
    }
    if !engine.started {
        return Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "El motor de la IA integrada no arranca en este equipo. Prueba «Usar solo \
                     el procesador» o elige otro proveedor en Ajustes → IA.",
                en: "The integrated AI engine does not start on this computer. Try \
                     \"Use the processor only\" or choose another provider in Settings > AI."
            )
            .to_string(),
            fix: Some(FixAction::OpenAiSettings),
            ..base
        };
    }
    let place = match (&engine.gpu, cpu_only) {
        (Some(gpu), false) => {
            trf!(es: "en la tarjeta gráfica ({gpu})", en: "on the graphics card ({gpu})")
        }
        _ => tr!(es: "en el procesador", en: "on the processor").to_string(),
    };
    let model = quoted(model);
    Check {
        detail: trf!(
            es: "Lista: {model} funcionará {place}.",
            en: "Ready: {model} will run {place}."
        ),
        ..base
    }
}

fn server_check(host: &str, port: u16, model: &str, reachable: bool) -> Check {
    let base = Check {
        id: CheckId::Ai,
        group: CheckGroup::Ai,
        status: CheckStatus::Ok,
        title: tr!(es: "Servidor local de IA", en: "Local AI server").to_string(),
        detail: String::new(),
        optional: true,
        fix: Some(FixAction::OpenAiSettings),
        technical: Some(format!("http://{host}:{port}/v1")),
    };
    match (reachable, model.trim().is_empty()) {
        (false, _) => Check {
            status: CheckStatus::Missing,
            detail: tr!(
                es: "El servidor local no responde. Ponlo en marcha o revisa su dirección en \
                     Ajustes → IA.",
                en: "The local server does not answer. Start it or check its address in \
                     Settings > AI."
            )
            .to_string(),
            ..base
        },
        (true, true) => Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "El servidor responde, pero falta elegir el modelo en Ajustes → IA.",
                en: "The server answers, but no model is chosen yet in Settings > AI."
            )
            .to_string(),
            ..base
        },
        (true, false) => Check {
            detail: {
                let model = quoted(model.trim());
                trf!(es: "Funciona con el modelo {model}.", en: "Works with the model {model}.")
            },
            fix: None,
            ..base
        },
    }
}

/// Snap interface that lets Scrivano use the desktop keyring.
pub const KEYRING_PLUG: &str = "password-manager-service";

fn remote_check(provider: &str, destination: &str, model: &str, configured: bool) -> Check {
    let base = Check {
        id: CheckId::Ai,
        group: CheckGroup::Ai,
        status: CheckStatus::Ok,
        title: provider.to_string(),
        detail: String::new(),
        optional: true,
        fix: Some(FixAction::OpenAiSettings),
        technical: Some(destination.to_string()),
    };
    if !configured || model.trim().is_empty() {
        return Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "Falta terminar de configurarlo en Ajustes → IA (dirección confirmada, clave \
                     o sesión, y modelo).",
                en: "Its setup is not finished in Settings > AI (confirmed address, key or \
                     session, and model)."
            )
            .to_string(),
            ..base
        };
    }
    Check {
        detail: {
            let destination = quoted(destination);
            let model = quoted(model.trim());
            trf!(
                es: "El texto de las reuniones se envía a {destination} (modelo {model}) y \
                     siempre se pide permiso antes de cada envío.",
                en: "Meeting text is sent to {destination} (model {model}) and you are always \
                     asked before each send."
            )
        },
        fix: None,
        ..base
    }
}

fn credentials_check(store: CredentialProbe, plug: Option<bool>) -> Check {
    let base = Check {
        id: CheckId::Credentials,
        group: CheckGroup::Ai,
        status: CheckStatus::Ok,
        title: tr!(es: "Claves de acceso", en: "Access keys").to_string(),
        detail: String::new(),
        optional: true,
        fix: None,
        technical: None,
    };
    match store {
        CredentialProbe::Keyring => Check {
            detail: tr!(
                es: "Las claves y sesiones se guardan en el llavero del sistema.",
                en: "Keys and sessions are stored in the system keyring."
            )
            .to_string(),
            ..base
        },
        CredentialProbe::File if plug == Some(false) => Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "Scrivano no tiene permiso para usar el llavero del sistema, así que las \
                     claves se guardan en un archivo que solo tú puedes leer, sin cifrar. Activa \
                     el permiso del llavero (password-manager-service) para guardarlas cifradas.",
                en: "Scrivano is not allowed to use the system keyring, so keys are stored in a \
                     file only you can read, not encrypted. Turn on the keyring permission \
                     (password-manager-service) to store them encrypted."
            )
            .to_string(),
            fix: Some(FixAction::OpenPermissions),
            technical: Some(format!("snap connect scrivano:{KEYRING_PLUG}")),
            ..base
        },
        CredentialProbe::File => Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "El llavero del sistema no responde, así que las claves se guardan en un \
                     archivo que solo tú puedes leer, sin cifrar.",
                en: "The system keyring does not answer, so keys are stored in a file only you \
                     can read, not encrypted."
            )
            .to_string(),
            ..base
        },
    }
}

/// Browser integration (optional: never counts as a problem, never blocks anything).
pub fn bridge_check(bridge: &BridgeHealth) -> Check {
    let base = Check {
        id: CheckId::BrowserBridge,
        group: CheckGroup::Browser,
        status: CheckStatus::Ok,
        title: tr!(es: "Extensión del navegador", en: "Browser extension").to_string(),
        detail: String::new(),
        optional: true,
        fix: Some(FixAction::OpenBrowserIntegration),
        technical: None,
    };
    if let BridgeListenerHealth::Failed(reason) = &bridge.listener {
        return Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "Scrivano no pudo abrir la conexión con el navegador. Grabar y transcribir \
                     funciona igual; solo faltan los datos de las reuniones de Meet.",
                en: "Scrivano could not open the connection with the browser. Recording and \
                     transcription work the same; only the Meet meeting details are missing."
            )
            .to_string(),
            technical: Some(reason.clone()),
            ..base
        };
    }
    match (&bridge.manifests, bridge.extension_seen) {
        (BridgeManifestHealth::Missing, _) => Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "El navegador todavía no sabe cómo hablar con Scrivano. Pulsa «Instalar \
                     en mis navegadores» en Ajustes, sección Sistema.",
                en: "The browser doesn't know how to reach Scrivano yet. Press \"Install for my \
                     browsers\" in Settings, System section."
            )
            .to_string(),
            ..base
        },
        (BridgeManifestHealth::NoBrowser, _) => Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "No se encontró Google Chrome, Chromium, Brave ni Microsoft Edge.",
                en: "Google Chrome, Chromium, Brave or Microsoft Edge was not found."
            )
            .to_string(),
            ..base
        },
        (_, true) => Check {
            detail: tr!(
                es: "La extensión está conectada: las reuniones de Meet se guardan con sus \
                     participantes.",
                en: "The extension is connected: Meet meetings are saved with their \
                     participants."
            )
            .to_string(),
            fix: None,
            ..base
        },
        (BridgeManifestHealth::CannotCheck, false) => Check {
            status: CheckStatus::Unknown,
            detail: tr!(
                es: "Desde el snap no se puede comprobar el navegador. Si ya copiaste la \
                     conexión, abre una reunión de Meet con la extensión instalada.",
                en: "The browser can't be checked from inside the snap. If you already copied \
                     the connection, open a Meet call with the extension installed."
            )
            .to_string(),
            ..base
        },
        (BridgeManifestHealth::Installed(_), false) => Check {
            status: CheckStatus::Warning,
            detail: tr!(
                es: "La extensión todavía no se ha conectado. Instálala en el navegador y abre \
                     una reunión de Meet.",
                en: "The extension hasn't connected yet. Install it in the browser and open a \
                     Meet call."
            )
            .to_string(),
            ..base
        },
    }
}

// ── Real probe ───────────────────────────────────────────────────────────────

/// Probe of the real system. Every external call has a timeout.
pub struct SystemProbe;

impl HealthProbe for SystemProbe {
    fn snap_name(&self) -> Option<String> {
        std::env::var_os("SNAP")?;
        ["SNAP_INSTANCE_NAME", "SNAP_NAME"]
            .iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|name| !name.trim().is_empty())
            .or_else(|| Some("scrivano".to_string()))
    }

    fn plug_connected(&self, plug: &str) -> Option<bool> {
        // Inside a strict snap `snapctl` is provided by the base (`/usr/bin/snapctl`).
        for program in ["snapctl", "/usr/bin/snapctl"] {
            if let Ok(out) = run_with_timeout(program, &["is-connected", plug], PROBE_TIMEOUT) {
                return match out.code {
                    Some(0) => Some(true),
                    Some(1) => Some(false),
                    _ => None,
                };
            }
        }
        None
    }

    fn audio(&self) -> AudioProbe {
        probe_audio()
    }

    fn model_file(&self, path: &Path) -> Option<ModelFileProbe> {
        let metadata = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
        let mut header = [0u8; 4];
        let read = std::fs::File::open(path)
            .and_then(|mut f| f.read_exact(&mut header))
            .is_ok();
        Some(ModelFileProbe {
            size: metadata.len(),
            header: if read { header } else { [0; 4] },
        })
    }

    fn storage(&self, folder: &Path) -> StorageProbe {
        let writable = std::fs::create_dir_all(folder).is_ok() && {
            let probe = folder.join(".scrivano-write-test");
            let ok = std::fs::write(&probe, b"ok").is_ok();
            let _ = std::fs::remove_file(&probe);
            ok
        };
        let free_bytes = free_space(folder);
        StorageProbe {
            writable,
            free_bytes,
        }
    }

    fn ollama(&self, host: &str, port: u16) -> OllamaProbe {
        let client = crate::ollama::OllamaClient::new(host, port);
        if !client.is_available() {
            return OllamaProbe::default();
        }
        OllamaProbe {
            reachable: true,
            models: client.list_models(),
        }
    }

    fn ai_engine(&self, cpu_only: bool) -> EngineProbe {
        let Some(path) = crate::notebook::embedded::find_sidecar(None) else {
            return EngineProbe::default();
        };
        let devices = crate::notebook::embedded::probe_engine(
            &path,
            cpu_only,
            std::time::Duration::from_secs(20),
        );
        EngineProbe {
            started: devices.is_some(),
            gpu: devices
                .as_deref()
                .and_then(scrivano_llm_protocol::usable_gpu)
                .map(|d| d.description.clone()),
            path: Some(path),
        }
    }

    fn openai_server(&self, host: &str, port: u16) -> bool {
        let config = crate::notebook::openai_compat::ServerConfig {
            host: host.to_string(),
            port,
            ..Default::default()
        };
        // Any HTTP answer (even 401 without the key) means the server is there.
        !matches!(
            crate::notebook::openai_compat::check_server(&config),
            Err(crate::notebook::llm::LlmError::ServerUnreachable)
                | Err(crate::notebook::llm::LlmError::Blocked(_))
        )
    }

    fn credential_store(&self) -> CredentialProbe {
        if crate::credentials::KeyringStore::default().is_available() {
            CredentialProbe::Keyring
        } else {
            CredentialProbe::File
        }
    }
}

// ── Fake probe (visual checks) ───────────────────────────────────────────────

/// Flags of [`FAKE_HEALTH_ENV`], if set.
pub fn fake_flags_from_env() -> Option<HashSet<String>> {
    let value = std::env::var(FAKE_HEALTH_ENV).ok()?;
    Some(parse_fake_flags(&value))
}

/// Splits `no-mic, low-disk` into flags.
pub fn parse_fake_flags(value: &str) -> HashSet<String> {
    value
        .split(',')
        .map(|flag| flag.trim().to_ascii_lowercase())
        .filter(|flag| !flag.is_empty())
        .collect()
}

/// Deterministic probe driven by flags (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct FakeProbe {
    pub flags: HashSet<String>,
}

impl FakeProbe {
    pub fn new(flags: HashSet<String>) -> Self {
        Self { flags }
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.contains(flag)
    }
}

impl HealthProbe for FakeProbe {
    fn snap_name(&self) -> Option<String> {
        (!self.has("no-snap")).then(|| "scrivano".to_string())
    }

    fn plug_connected(&self, plug: &str) -> Option<bool> {
        if self.has("unknown-plugs") {
            return None;
        }
        Some(!self.has(&format!("no-{}", plug)))
    }

    fn credential_store(&self) -> CredentialProbe {
        if self.has("no-keyring") || self.has(&format!("no-{KEYRING_PLUG}")) {
            CredentialProbe::File
        } else {
            CredentialProbe::Keyring
        }
    }

    fn audio(&self) -> AudioProbe {
        let blocked =
            self.has("no-audio-server") || self.has("no-pulseaudio") || self.has("no-audio-record");
        if blocked {
            return AudioProbe::default();
        }
        let device = |name: &str, id: &str, is_input| AudioDevice {
            name: name.to_string(),
            id: id.to_string(),
            is_input,
            detail: id.to_string(),
            monitor_source: (!is_input).then(|| format!("{id}.monitor")),
        };
        AudioProbe {
            server_reachable: true,
            inputs: if self.has("no-mic") {
                Vec::new()
            } else {
                vec![
                    // Simulated device names, shown as the system would report them.
                    // i18n-ignore
                    device("Micrófono interno", "alsa_input.pci.analog-stereo", true),
                    device("Auriculares USB", "alsa_input.usb-headset.mono", true),
                ]
            },
            outputs: if self.has("no-output") {
                Vec::new()
            } else {
                vec![device(
                    "Altavoces integrados",
                    "alsa_output.pci.analog-stereo",
                    false,
                )]
            },
            default_source: None,
            default_sink: None,
        }
    }

    fn model_file(&self, _path: &Path) -> Option<ModelFileProbe> {
        if self.has("no-model") {
            return None;
        }
        let header = if self.has("bad-model") {
            [0; 4]
        } else {
            GGML_MAGIC
        };
        Some(ModelFileProbe {
            size: 539_212_467,
            header,
        })
    }

    fn storage(&self, _folder: &Path) -> StorageProbe {
        StorageProbe {
            writable: !self.has("read-only"),
            free_bytes: Some(if self.has("low-disk") {
                1_200_000_000
            } else {
                118_000_000_000
            }),
        }
    }

    fn ollama(&self, _host: &str, _port: u16) -> OllamaProbe {
        if self.has("no-ollama") {
            return OllamaProbe::default();
        }
        OllamaProbe {
            reachable: true,
            models: if self.has("ollama-no-models") {
                Vec::new()
            } else {
                vec!["llama3.2".to_string(), "gemma3:4b".to_string()]
            },
        }
    }

    fn ai_engine(&self, cpu_only: bool) -> EngineProbe {
        if self.has("no-ai-engine") {
            return EngineProbe::default();
        }
        EngineProbe {
            path: Some(PathBuf::from("/snap/scrivano/current/scrivano-llm")),
            started: !self.has("ai-engine-fails"),
            gpu: (!cpu_only && !self.has("ai-cpu")).then(|| "NVIDIA GeForce RTX 3060".to_string()),
        }
    }

    fn openai_server(&self, _host: &str, _port: u16) -> bool {
        !self.has("no-openai-server")
    }
}

/// The probe to use: [`FakeProbe`] when [`FAKE_HEALTH_ENV`] is set, else [`SystemProbe`].
pub fn default_probe() -> Box<dyn HealthProbe + Send> {
    match fake_flags_from_env() {
        Some(flags) => Box::new(FakeProbe::new(flags)),
        None => Box::new(SystemProbe),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_label_tells_bytes_and_recording_time() {
        assert_eq!(
            free_space_label(120_000_000_000),
            "Espacio libre: 120 GB (unas 173 horas de grabación)"
        );
        assert_eq!(
            free_space_label(300_000_000),
            "Espacio libre: 300 MB (menos de 1 hora de grabación)"
        );
    }

    fn config() -> HealthConfig {
        HealthConfig {
            recordings_folder: PathBuf::from("/home/ana/Scrivano/recordings"),
            model_path: PathBuf::from("/home/ana/models/ggml-small.bin"),
            model_failed: false,
            backend: Some(WhisperBackend::Cpu),
            ollama_host: "localhost".to_string(),
            ollama_port: 11434,
            ai: AiTarget::Ollama,
            bridge: None,
        }
    }

    /// FR-0: with integration off there is no browser check at all (no nag).
    #[test]
    fn no_browser_check_while_integration_is_off() {
        let report = run_checks(&fake("ok"), &config());
        assert!(report.get(CheckId::BrowserBridge).is_none());
        assert_eq!(report.group(CheckGroup::Browser).count(), 0);
    }

    #[test]
    fn browser_check_is_optional_and_explains_each_state() {
        let with = |listener, manifests, seen| HealthConfig {
            bridge: Some(BridgeHealth {
                listener,
                manifests,
                extension_seen: seen,
            }),
            ..config()
        };
        let ok = run_checks(
            &fake("ok"),
            &with(
                BridgeListenerHealth::Listening,
                BridgeManifestHealth::Installed(vec!["Chromium".into()]),
                true,
            ),
        );
        let check = ok.get(CheckId::BrowserBridge).expect("check");
        assert_eq!(check.status, CheckStatus::Ok);
        assert_eq!(check.group, CheckGroup::Browser);
        let cases = [
            (
                BridgeListenerHealth::Failed("denied".into()),
                BridgeManifestHealth::Installed(vec![]),
                true,
                CheckStatus::Warning,
            ),
            (
                BridgeListenerHealth::Listening,
                BridgeManifestHealth::Missing,
                false,
                CheckStatus::Warning,
            ),
            (
                BridgeListenerHealth::Listening,
                BridgeManifestHealth::NoBrowser,
                false,
                CheckStatus::Warning,
            ),
            (
                BridgeListenerHealth::Listening,
                BridgeManifestHealth::Installed(vec![]),
                false,
                CheckStatus::Warning,
            ),
            (
                BridgeListenerHealth::Listening,
                BridgeManifestHealth::CannotCheck,
                false,
                CheckStatus::Unknown,
            ),
            (
                BridgeListenerHealth::Listening,
                BridgeManifestHealth::CannotCheck,
                true,
                CheckStatus::Ok,
            ),
        ];
        let baseline = run_checks(&fake("ok"), &config()).problem_count();
        for (listener, manifests, seen, expected) in cases {
            let report = run_checks(&fake("ok"), &with(listener, manifests, seen));
            let check = report.get(CheckId::BrowserBridge).expect("check");
            assert_eq!(check.status, expected);
            assert!(check.optional && !check.detail.is_empty());
            assert_eq!(
                report.problem_count(),
                baseline,
                "never counts as a problem"
            );
        }
        let failed = bridge_check(&BridgeHealth {
            listener: BridgeListenerHealth::Failed("denied".into()),
            manifests: BridgeManifestHealth::Missing,
            extension_seen: false,
        });
        assert_eq!(failed.technical.as_deref(), Some("denied"));
        assert_eq!(failed.fix, Some(FixAction::OpenBrowserIntegration));
    }

    fn embedded(installed: bool, cpu_only: bool) -> HealthConfig {
        HealthConfig {
            ai: AiTarget::Embedded {
                model: "Qwen 3.5 4B".into(),
                installed,
                cpu_only,
            },
            ..config()
        }
    }

    #[test]
    fn the_ai_check_follows_the_chosen_provider() {
        let report = run_checks(&fake("ok"), &embedded(true, false));
        assert!(report.get(CheckId::Ollama).is_none());
        let ai = report.get(CheckId::Ai).expect("ai check");
        assert_eq!(ai.status, CheckStatus::Ok);
        assert_eq!(
            ai.detail,
            "Lista: «Qwen 3.5 4B» funcionará en la tarjeta gráfica (NVIDIA GeForce RTX 3060)."
        );
        let cpu = run_checks(&fake("ok"), &embedded(true, true));
        assert!(cpu
            .get(CheckId::Ai)
            .expect("ai")
            .detail
            .ends_with("en el procesador."));

        let missing = run_checks(&fake("ok"), &embedded(false, false));
        let ai = missing.get(CheckId::Ai).expect("ai");
        assert_eq!(ai.status, CheckStatus::Missing);
        assert_eq!(ai.fix, Some(FixAction::OpenAiSettings));
        assert!(ai.optional, "the AI never counts as a problem");
        assert_eq!(missing.problem_count(), 0);

        let no_engine = run_checks(&fake("no-ai-engine"), &embedded(true, false));
        assert!(no_engine
            .get(CheckId::Ai)
            .expect("ai")
            .detail
            .contains("Reinstala"));
        let fails = run_checks(&fake("ai-engine-fails"), &embedded(true, false));
        assert_eq!(status(&fails, CheckId::Ai), CheckStatus::Warning);
    }

    #[test]
    fn remote_providers_say_where_text_goes_and_where_keys_are() {
        let remote = |configured: bool| HealthConfig {
            ai: AiTarget::Remote {
                provider: "OpenRouter".into(),
                destination: "https://openrouter.ai/api/v1".into(),
                model: "openai/gpt-x".into(),
                configured,
            },
            ..config()
        };
        let ok = run_checks(&fake("ok"), &remote(true));
        let ai = ok.get(CheckId::Ai).expect("ai");
        assert_eq!(ai.status, CheckStatus::Ok);
        assert!(ai.detail.contains("https://openrouter.ai/api/v1"));
        assert_eq!(status(&ok, CheckId::Credentials), CheckStatus::Ok);
        assert_eq!(
            status(&run_checks(&fake("ok"), &remote(false)), CheckId::Ai),
            CheckStatus::Warning
        );
        // Snap without the keyring permission: file fallback, with the command to fix it.
        let no_plug = run_checks(&fake("no-password-manager-service"), &remote(true));
        let creds = no_plug.get(CheckId::Credentials).expect("credentials");
        assert_eq!(creds.status, CheckStatus::Warning);
        assert_eq!(creds.fix, Some(FixAction::OpenPermissions));
        assert_eq!(
            creds.technical.as_deref(),
            Some("snap connect scrivano:password-manager-service")
        );
        assert!(creds.optional);
        let no_keyring = run_checks(&fake("no-keyring"), &remote(true));
        let creds = no_keyring.get(CheckId::Credentials).expect("credentials");
        assert_eq!(creds.status, CheckStatus::Warning);
        assert_eq!(creds.fix, None);
        let en = crate::i18n::with_lang(crate::i18n::Lang::En, || {
            run_checks(&fake("no-keyring"), &remote(true))
        });
        assert!(en
            .get(CheckId::Credentials)
            .expect("credentials")
            .detail
            .contains("only you can read"));
        // Local providers never show the line.
        assert!(run_checks(&fake("ok"), &config())
            .get(CheckId::Credentials)
            .is_none());
    }

    #[test]
    fn a_local_server_needs_to_answer_and_a_model() {
        let server = |model: &str| HealthConfig {
            ai: AiTarget::OpenAiCompatible {
                host: "127.0.0.1".into(),
                port: 9931,
                model: model.into(),
            },
            ..config()
        };
        let ok = run_checks(&fake("ok"), &server("qwen"));
        assert_eq!(status(&ok, CheckId::Ai), CheckStatus::Ok);
        let no_model = run_checks(&fake("ok"), &server(""));
        assert_eq!(status(&no_model, CheckId::Ai), CheckStatus::Warning);
        let down = run_checks(&fake("no-openai-server"), &server("qwen"));
        assert_eq!(status(&down, CheckId::Ai), CheckStatus::Missing);
        assert_eq!(
            down.get(CheckId::Ai).expect("ai").technical.as_deref(),
            Some("http://127.0.0.1:9931/v1")
        );
    }

    fn fake(flags: &str) -> FakeProbe {
        FakeProbe::new(parse_fake_flags(flags))
    }

    fn report(flags: &str) -> HealthReport {
        run_checks(&fake(flags), &config())
    }

    fn status(report: &HealthReport, id: CheckId) -> CheckStatus {
        report.get(id).expect("check present").status
    }

    #[test]
    fn everything_fine_has_no_problems() {
        let report = report("ok");
        assert_eq!(report.problem_count(), 0);
        assert_eq!(summary_label(report.problem_count()), "Todo listo");
        assert!(report.recording_blocker().is_none());
        assert!(report.missing_plugs().is_empty());
        assert_eq!(report.snap_name.as_deref(), Some("scrivano"));
        assert_eq!(report.inputs.len(), 2);
    }

    #[test]
    fn every_plug_is_checked_inside_a_snap() {
        let report = report("ok");
        for spec in &PLUGS {
            assert_eq!(status(&report, CheckId::Plug(spec.plug)), CheckStatus::Ok);
        }
        assert!(report.get(CheckId::NotSnap).is_none());
    }

    #[test]
    fn outside_a_snap_there_are_no_plug_checks() {
        let report = report("no-snap");
        assert!(report
            .checks
            .iter()
            .all(|c| !matches!(c.id, CheckId::Plug(_))));
        assert_eq!(status(&report, CheckId::NotSnap), CheckStatus::Ok);
        assert_eq!(report.problem_count(), 0);
    }

    #[test]
    fn missing_microphone_permission_blocks_recording_with_a_fix() {
        let report = report("no-audio-record");
        let mic = report.get(CheckId::Plug("audio-record")).unwrap();
        assert_eq!(mic.status, CheckStatus::Missing);
        assert_eq!(mic.fix, Some(FixAction::OpenPermissions));
        assert_eq!(report.missing_plugs(), vec!["audio-record"]);
        assert_eq!(
            report.recording_blocker(),
            Some(RecordingBlocker::Permission)
        );
        // Permission + the sound service that stops answering because of it.
        assert_eq!(report.problem_count(), 2);
        assert_eq!(summary_label(report.problem_count()), "Revisa 2 problemas");
    }

    #[test]
    fn optional_permissions_and_ollama_never_count_as_problems() {
        let report = report("no-removable-media,no-ollama");
        assert_eq!(
            status(&report, CheckId::Plug("removable-media")),
            CheckStatus::Warning
        );
        assert_eq!(status(&report, CheckId::Ollama), CheckStatus::Missing);
        assert_eq!(report.problem_count(), 0);
        assert_eq!(
            report.get(CheckId::Ollama).unwrap().fix,
            Some(FixAction::OpenOllamaDownload)
        );
        assert!(
            report.missing_plugs().is_empty(),
            "optional plugs are warnings"
        );
    }

    #[test]
    fn unknown_plug_state_is_not_a_problem() {
        let report = report("unknown-plugs");
        assert_eq!(
            status(&report, CheckId::Plug("audio-record")),
            CheckStatus::Unknown
        );
        assert_eq!(report.problem_count(), 0);
        assert!(report.recording_blocker().is_none());
    }

    #[test]
    fn sound_service_down_marks_devices_unknown() {
        let report = report("no-audio-server");
        assert_eq!(status(&report, CheckId::AudioServer), CheckStatus::Missing);
        assert_eq!(status(&report, CheckId::Microphone), CheckStatus::Unknown);
        assert_eq!(status(&report, CheckId::Output), CheckStatus::Unknown);
        assert_eq!(
            report.recording_blocker(),
            Some(RecordingBlocker::AudioServer)
        );
        assert_eq!(
            report.get(CheckId::AudioServer).unwrap().fix,
            Some(FixAction::OpenPermissions),
            "inside a snap the usual cause is a permission"
        );
    }

    #[test]
    fn missing_devices_are_problems() {
        let report = report("no-mic,no-output");
        assert_eq!(status(&report, CheckId::Microphone), CheckStatus::Missing);
        assert_eq!(status(&report, CheckId::Output), CheckStatus::Missing);
        assert_eq!(report.problem_count(), 2);
    }

    #[test]
    fn device_detail_names_the_devices() {
        let report = report("ok");
        let mic = report.get(CheckId::Microphone).unwrap();
        assert!(mic.detail.contains("Micrófono interno"), "{}", mic.detail);
        assert!(mic.detail.contains('2'));
    }

    #[test]
    fn model_states() {
        let missing = report("no-model");
        let model = missing.get(CheckId::Model).unwrap();
        assert_eq!(model.status, CheckStatus::Missing);
        // The fix is the download button, not copying files by hand.
        assert_eq!(model.fix, Some(FixAction::DownloadModel));
        assert!(model.detail.contains("Descárgalo"), "{}", model.detail);
        assert!(!model.detail.contains("Copia"), "{}", model.detail);

        let bad = report("bad-model");
        assert_eq!(status(&bad, CheckId::Model), CheckStatus::Warning);
        assert_eq!(
            bad.get(CheckId::Model).unwrap().fix,
            Some(FixAction::DownloadModel)
        );

        let ok = report("ok");
        let model = ok.get(CheckId::Model).unwrap();
        assert_eq!(model.status, CheckStatus::Ok);
        assert!(model.detail.contains("ggml-small.bin"));
        assert!(model.detail.contains("539 MB"), "{}", model.detail);
    }

    #[test]
    fn model_that_failed_to_load_is_a_warning() {
        let cfg = HealthConfig {
            model_failed: true,
            backend: None,
            ..config()
        };
        let report = run_checks(&fake("ok"), &cfg);
        assert_eq!(status(&report, CheckId::Model), CheckStatus::Warning);
        assert_eq!(status(&report, CheckId::Backend), CheckStatus::Unknown);
    }

    #[test]
    fn a_model_not_loaded_yet_is_fine() {
        // It loads with the first transcription and is released when idle.
        let cfg = HealthConfig {
            backend: None,
            ..config()
        };
        let report = run_checks(&fake("ok"), &cfg);
        assert_eq!(status(&report, CheckId::Model), CheckStatus::Ok);
        let backend = report.get(CheckId::Backend).unwrap();
        assert_eq!(backend.status, CheckStatus::Unknown);
        assert!(
            backend.detail.contains("primera transcripción"),
            "{}",
            backend.detail
        );
    }

    #[test]
    fn backend_is_explained_in_plain_words() {
        let cuda = HealthConfig {
            backend: Some(WhisperBackend::Cuda),
            ..config()
        };
        let report = run_checks(&fake("ok"), &cuda);
        assert!(report
            .get(CheckId::Backend)
            .unwrap()
            .detail
            .contains("tarjeta gráfica"));
    }

    #[test]
    fn storage_states() {
        let low = report("low-disk");
        let storage = low.get(CheckId::Storage).unwrap();
        assert_eq!(storage.status, CheckStatus::Warning);
        assert!(storage.detail.contains("1,2 GB"), "{}", storage.detail);
        assert!(
            storage.detail.contains("unas 1,7 horas"),
            "{}",
            storage.detail
        );

        let ro = report("read-only");
        let storage = ro.get(CheckId::Storage).unwrap();
        assert_eq!(storage.status, CheckStatus::Missing);
        assert_eq!(storage.fix, Some(FixAction::ChangeRecordingsFolder));

        let ok = report("ok");
        assert!(ok
            .get(CheckId::Storage)
            .unwrap()
            .detail
            .contains("unas 170 horas"));
    }

    #[test]
    fn ollama_without_models_is_a_soft_warning() {
        let report = report("ollama-no-models");
        assert_eq!(status(&report, CheckId::Ollama), CheckStatus::Warning);
        assert_eq!(report.problem_count(), 0);
    }

    #[test]
    fn recording_hours_use_two_48khz_tracks() {
        assert_eq!(BYTES_PER_RECORDING_HOUR, 691_200_000);
        assert!((recording_hours_that_fit(691_200_000) - 1.0).abs() < 1e-9);
        assert!((recording_hours_that_fit(6_912_000_000) - 10.0).abs() < 1e-9);
        assert_eq!(recording_hours_that_fit(0), 0.0);
    }

    #[test]
    fn hours_are_formatted_for_people() {
        assert_eq!(format_hours(0.4), "menos de 1 hora");
        assert_eq!(format_hours(1.0), "alrededor de 1 hora");
        assert_eq!(format_hours(3.0), "unas 3 horas");
        assert_eq!(format_hours(1.74), "unas 1,7 horas");
        assert_eq!(format_hours(9.99), "unas 9,9 horas");
        assert_eq!(format_hours(170.7), "unas 170 horas");
        assert_eq!(format_hours(f64::NAN), "menos de 1 hora");
    }

    #[test]
    fn bytes_are_formatted_in_spanish_notation() {
        assert_eq!(format_bytes(850_000), "850 KB");
        assert_eq!(format_bytes(539_212_467), "539 MB");
        assert_eq!(format_bytes(1_200_000_000), "1,2 GB");
        assert_eq!(format_bytes(118_000_000_000), "118 GB");
    }

    #[test]
    fn df_output_is_parsed_in_any_locale() {
        let es = "S.ficheros     bloques de 1024    Usados Disponibles Capacidad Montado en\n\
                  /dev/nvme0n1p7       666370200 565327888    67119196       90% /\n";
        assert_eq!(parse_df_available(es), Some(67_119_196 * 1024));
        assert_eq!(parse_df_available("Filesystem\n"), None);
        assert_eq!(parse_df_available(""), None);
    }

    #[test]
    fn ggml_header_is_recognised() {
        assert!(is_ggml_header(b"lmgg\x99\xca"));
        assert!(!is_ggml_header(b"GGUF"));
        assert!(!is_ggml_header(b"lm"));
    }

    #[test]
    fn capture_failures_are_explained_without_jargon() {
        let server = capture_failure_message(CaptureFailure::ServerUnavailable, false);
        assert!(server.contains("permiso"));
        let saved = capture_failure_message(CaptureFailure::Interrupted, true);
        assert!(saved.contains("Se guarda"));
        let lost = capture_failure_message(CaptureFailure::Interrupted, false);
        assert!(lost.contains("no llegó a guardarse"));
        for text in [server, saved, lost] {
            for jargon in ["PulseAudio", "pactl", "plug", "sink", "monitor"] {
                assert!(!text.contains(jargon), "{} in {}", jargon, text);
            }
        }
    }

    #[test]
    fn connect_command_lists_every_plug() {
        assert_eq!(
            connect_command("scrivano", &["audio-record", "pulseaudio"]),
            "sudo snap connect scrivano:audio-record && sudo snap connect scrivano:pulseaudio"
        );
    }

    #[test]
    fn plug_specs_have_settings_labels() {
        assert_eq!(
            plug_spec("audio-record").map(|s| s.settings_label()),
            Some("Grabar sonidos")
        );
        assert_eq!(
            plug_spec("pulseaudio").map(|s| s.settings_label()),
            Some("Reproducir y grabar sonidos")
        );
        assert!(plug_spec("x11").is_none());
    }

    #[test]
    fn fake_flags_are_trimmed_and_lowercased() {
        let flags = parse_fake_flags(" No-Mic , ,low-disk");
        assert!(flags.contains("no-mic"));
        assert!(flags.contains("low-disk"));
        assert_eq!(flags.len(), 2);
    }

    #[test]
    fn groups_keep_check_order() {
        let report = report("ok");
        let sound: Vec<CheckId> = report.group(CheckGroup::Sound).map(|c| c.id).collect();
        assert_eq!(
            sound,
            vec![CheckId::AudioServer, CheckId::Microphone, CheckId::Output]
        );
    }

    #[test]
    fn real_storage_probe_detects_a_writable_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = SystemProbe.storage(&dir.path().join("recordings"));
        assert!(storage.writable);
        assert!(storage.free_bytes.unwrap_or(0) > 0);
        assert!(!dir.path().join("recordings/.scrivano-write-test").exists());
    }

    #[test]
    fn real_model_probe_reads_size_and_header() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("ggml-test.bin");
        std::fs::write(&path, b"lmgg-rest-of-model").expect("write");
        let probe = SystemProbe.model_file(&path).expect("exists");
        assert!(is_ggml_header(&probe.header));
        assert_eq!(probe.size, 18);
        assert!(SystemProbe
            .model_file(&dir.path().join("nope.bin"))
            .is_none());
    }

    #[test]
    fn texts_are_translated_to_english() {
        use crate::i18n::{with_lang, Lang};
        with_lang(Lang::En, || {
            assert_eq!(summary_label(0), "All set");
            assert_eq!(summary_label(1), "1 issue to review");
            assert_eq!(summary_label(3), "3 issues to review");
            assert_eq!(format_hours(0.4), "less than 1 hour");
            assert_eq!(format_hours(1.74), "about 1.7 hours");
            assert_eq!(format_bytes(1_200_000_000), "1.2 GB");
            assert_eq!(
                free_space_label(120_000_000_000),
                "Free space: 120 GB (about 173 hours of recording)"
            );
            assert_eq!(
                plug_spec("audio-record").map(|s| s.settings_label()),
                Some("Record audio")
            );
            assert_eq!(CheckGroup::Ai.label(), "Optional AI");

            let report = run_checks(&fake("ok"), &config());
            let mic = report.get(CheckId::Microphone).expect("mic");
            assert_eq!(mic.detail, "Found 2: \"Micrófono interno\" and others.");
            let ollama = report.get(CheckId::Ollama).expect("ollama");
            assert_eq!(ollama.detail, "Works with 2 installed models.");
            let ai = run_checks(&fake("ok"), &embedded(true, true));
            assert_eq!(
                ai.get(CheckId::Ai).expect("ai").detail,
                "Ready: \"Qwen 3.5 4B\" will run on the processor."
            );
        });
    }

    #[test]
    fn ollama_model_count_uses_singular_for_one() {
        let one = OllamaProbe {
            reachable: true,
            models: vec!["llama3.2".to_string()],
        };
        assert_eq!(
            ollama_check(&one, &config()).detail,
            "Funciona con 1 modelo instalado."
        );
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(
                ollama_check(&one, &config()).detail,
                "Works with 1 installed model."
            );
        });
    }
}
