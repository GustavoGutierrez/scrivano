//! Audio device management module for Scrivano.
//!
//! Devices come from the PulseAudio introspection API ([`crate::capture::pulse`]); the
//! `pactl` command line is only a fallback when introspection fails. Outputs are keyed by
//! their sink name and carry the monitor source the server reports for them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::appearance::ThemeMode;
use crate::process_util::{run_with_timeout, RunError};

/// Longest wait for one `pactl` call (a stuck audio server must never freeze the app).
const PACTL_TIMEOUT: Duration = Duration::from_secs(4);

static PACTL_FAILURE_LOGGED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AudioDevice {
    /// Descriptive name ("MV-SILICON GS3 · USB").
    pub name: String,
    /// Stable selection key: the source name (inputs) or the sink name (outputs).
    pub id: String,
    pub is_input: bool,
    /// Full technical identifier, shown under "Ver detalles".
    #[serde(default)]
    pub detail: String,
    /// Outputs: the source that records what plays there (`monitor_source_name`).
    #[serde(default)]
    pub monitor_source: Option<String>,
}

/// Plain bus name for `device.bus` ("usb" → "USB").
pub fn bus_label(bus: &str) -> Option<&'static str> {
    match bus.trim().to_ascii_lowercase().as_str() {
        "usb" => Some("USB"),
        "bluetooth" => Some("Bluetooth"),
        "pci" | "isa" => Some(tr!(es: "Integrado", en: "Built-in")),
        "firewire" => Some("FireWire"),
        "hdmi" => Some("HDMI"),
        _ => None,
    }
}

/// "Description · Bus" unless the description already names the bus.
pub fn descriptive_name(description: &str, bus: Option<&str>) -> String {
    let description = description.trim();
    match bus.and_then(bus_label) {
        Some(label) if !description.to_lowercase().contains(&label.to_lowercase()) => {
            format!("{description} · {label}")
        }
        _ => description.to_string(),
    }
}

fn pactl_candidates() -> Vec<String> {
    let mut candidates = Vec::new();

    if let Ok(custom) = std::env::var("SCRIVANO_PACTL_PATH") {
        if !custom.trim().is_empty() {
            candidates.push(custom);
        }
    }

    candidates.push("pactl".to_string());

    if let Ok(snap_dir) = std::env::var("SNAP") {
        candidates.push(format!("{}/usr/bin/pactl", snap_dir));
    }

    candidates.push("/usr/bin/pactl".to_string());

    candidates
}

fn run_pactl(args: &[&str]) -> Option<String> {
    let mut errors = Vec::new();

    for candidate in pactl_candidates() {
        match run_with_timeout(&candidate, args, PACTL_TIMEOUT) {
            Ok(out) if out.success() => return Some(out.stdout),
            Ok(out) => {
                errors.push(format!(
                    "candidate='{}' status={:?} stderr='{}'",
                    candidate,
                    out.code,
                    out.stderr.trim()
                ));
            }
            // A hung server will hang every candidate the same way: stop here.
            Err(RunError::TimedOut) => {
                errors.push(format!("candidate='{}' timed out", candidate));
                break;
            }
            Err(RunError::Spawn(e)) => {
                errors.push(format!("candidate='{}' error='{}'", candidate, e));
            }
        }
    }

    if !errors.is_empty() && !PACTL_FAILURE_LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!(
            "[audio_devices] pactl command failed for all candidates: {}",
            errors.join(" | ")
        );
    }

    None
}

fn parse_short_list_name(line: &str) -> Option<&str> {
    let mut tab_parts = line.split('\t');
    if let (Some(_idx), Some(name)) = (tab_parts.next(), tab_parts.next()) {
        let name = name.trim();
        if !name.is_empty() {
            return Some(name);
        }
    }

    let mut ws_parts = line.split_whitespace();
    let _idx = ws_parts.next()?;
    let name = ws_parts.next()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn parse_input_devices(output: &str) -> Vec<AudioDevice> {
    output
        .lines()
        .filter_map(parse_short_list_name)
        .filter(|name| !name.contains(".monitor"))
        .map(|source_name| AudioDevice {
            name: source_name.to_string(),
            id: source_name.to_string(),
            is_input: true,
            detail: source_name.to_string(),
            monitor_source: None,
        })
        .collect()
}

fn parse_output_devices(output: &str) -> Vec<AudioDevice> {
    output
        .lines()
        .filter_map(parse_short_list_name)
        .map(|sink_name| AudioDevice {
            name: sink_name.to_string(),
            id: sink_name.to_string(),
            is_input: false,
            detail: sink_name.to_string(),
            monitor_source: None,
        })
        .collect()
}

/// Maps sink names to the monitor source `pactl list sinks` reports ("Monitor Source:").
fn parse_monitor_sources(output: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut current_name: Option<String> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix("Name:") {
            current_name = Some(name.trim().to_string());
        } else if let Some(monitor) = trimmed.strip_prefix("Monitor Source:") {
            if let Some(name) = current_name.clone() {
                let monitor = monitor.trim();
                if !monitor.is_empty() {
                    map.insert(name, monitor.to_string());
                }
            }
        }
    }
    map
}

/// Maps device names to their human description from `pactl list sources|sinks`
/// (blocks with `Name: alsa_input…` followed by `Description: Micrófono interno`).
fn parse_descriptions(output: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut current_name: Option<String> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix("Name:") {
            current_name = Some(name.trim().to_string());
        } else if let Some(description) = trimmed.strip_prefix("Description:") {
            let description = description.trim();
            if let Some(name) = current_name.take() {
                if !description.is_empty() {
                    map.insert(name, description.to_string());
                }
            }
        }
    }
    map
}

/// Replaces technical device names with their description when one is known.
fn apply_descriptions(devices: &mut [AudioDevice], descriptions: &HashMap<String, String>) {
    for device in devices {
        if let Some(description) = descriptions.get(&device.id) {
            device.name = description.clone();
        }
    }
}

fn describe_inputs(devices: &mut [AudioDevice]) {
    if let Some(list) = run_pactl(&["list", "sources"]) {
        apply_descriptions(devices, &parse_descriptions(&list));
    }
}

fn describe_outputs(devices: &mut [AudioDevice]) {
    if let Some(list) = run_pactl(&["list", "sinks"]) {
        apply_descriptions(devices, &parse_descriptions(&list));
        let monitors = parse_monitor_sources(&list);
        for device in devices.iter_mut() {
            device.monitor_source = monitors.get(&device.id).cloned();
        }
    }
}

fn parse_default_from_info(output: &str, key: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim() == key {
            let value = v.trim();
            if value.is_empty() {
                None
            } else {
                Some(value.to_string())
            }
        } else {
            None
        }
    })
}

/// Microphones the audio server reports (no fallback entry), with friendly names.
fn real_input_devices() -> Vec<AudioDevice> {
    let mut devices = run_pactl(&["list", "short", "sources"])
        .map(|v| parse_input_devices(&v))
        .unwrap_or_default();

    if devices.is_empty() {
        devices = run_pactl(&["list", "sources", "short"])
            .map(|v| parse_input_devices(&v))
            .unwrap_or_default();
    }
    describe_inputs(&mut devices);
    devices
}

/// Outputs the audio server reports (no fallback entry), with friendly names.
fn real_output_devices() -> Vec<AudioDevice> {
    let mut devices = run_pactl(&["list", "short", "sinks"])
        .map(|v| parse_output_devices(&v))
        .unwrap_or_default();

    if devices.is_empty() {
        devices = run_pactl(&["list", "sinks", "short"])
            .map(|v| parse_output_devices(&v))
            .unwrap_or_default();
    }
    describe_outputs(&mut devices);
    devices
}

/// What the audio server answered, for the environment checks and the device pickers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioProbe {
    /// The sound service answers.
    pub server_reachable: bool,
    /// Real microphones (no placeholder, monitors excluded).
    pub inputs: Vec<AudioDevice>,
    /// Real outputs (no placeholder), with their monitor sources.
    pub outputs: Vec<AudioDevice>,
    pub default_source: Option<String>,
    pub default_sink: Option<String>,
}

impl AudioProbe {
    /// Monitor source of the output `sink` (the system track records it).
    pub fn monitor_of(&self, sink: &str) -> Option<&str> {
        self.outputs
            .iter()
            .find(|d| d.id == sink)
            .and_then(|d| d.monitor_source.as_deref())
    }
}

/// Asks the audio server whether it answers and which devices it has: introspection
/// first, `pactl` as a fallback. Every call has a timeout, so this never blocks for long
/// (still, prefer calling it off the UI thread).
pub fn probe_audio() -> AudioProbe {
    match crate::capture::pulse::discover_devices() {
        Ok(probe) => probe,
        Err(e) => {
            eprintln!("[audio_devices] introspección no disponible ({e}); se usa pactl");
            probe_with_pactl()
        }
    }
}

fn probe_with_pactl() -> AudioProbe {
    let Some(info) = run_pactl(&["info"]) else {
        return AudioProbe::default();
    };
    AudioProbe {
        server_reachable: true,
        inputs: real_input_devices(),
        outputs: real_output_devices(),
        default_source: parse_default_from_info(&info, "Default Source"),
        default_sink: parse_default_from_info(&info, "Default Sink"),
    }
}

/// Device list for pickers: the real devices, or one "default" placeholder.
pub fn with_input_fallback(mut devices: Vec<AudioDevice>) -> Vec<AudioDevice> {
    if devices.is_empty() {
        devices.push(AudioDevice {
            name: tr!(es: "Micrófono predeterminado", en: "Default microphone").to_string(),
            id: "default".to_string(),
            is_input: true,
            detail: "default".to_string(),
            monitor_source: None,
        });
    }
    devices
}

/// Device list for pickers: the real outputs, or one "default" placeholder (whose
/// monitor is the server's `@DEFAULT_MONITOR@` alias).
pub fn with_output_fallback(mut devices: Vec<AudioDevice>) -> Vec<AudioDevice> {
    if devices.is_empty() {
        devices.push(AudioDevice {
            name: tr!(es: "Salida predeterminada", en: "Default output").to_string(),
            id: "default".to_string(),
            is_input: false,
            detail: "@DEFAULT_MONITOR@".to_string(),
            monitor_source: Some("@DEFAULT_MONITOR@".to_string()),
        });
    }
    devices
}

/// Index of the saved device in `devices`. Settings written before 1.6 stored outputs as
/// `<sink>.monitor`; that value still selects the sink.
pub fn saved_device_index(devices: &[AudioDevice], saved: Option<&str>) -> Option<usize> {
    let saved = saved?.trim();
    devices.iter().position(|d| d.id == saved).or_else(|| {
        let legacy = saved.strip_suffix(".monitor")?;
        devices.iter().position(|d| d.id == legacy)
    })
}

/// Inputs and outputs for the pickers (with placeholders when the server lists none).
pub fn get_devices() -> AudioProbe {
    let mut probe = probe_audio();
    probe.inputs = with_input_fallback(std::mem::take(&mut probe.inputs));
    probe.outputs = with_output_fallback(std::mem::take(&mut probe.outputs));
    probe
}

pub fn get_input_devices() -> Vec<AudioDevice> {
    get_devices().inputs
}

pub fn get_output_devices() -> Vec<AudioDevice> {
    get_devices().outputs
}

/// Persisted application settings (`~/.config/Scrivano/settings.toml`).
///
/// `#[serde(default)]` lets files written by older versions (missing newer keys) load
/// with defaults for the missing keys instead of being discarded.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub input_device_id: Option<String>,
    pub output_device_id: Option<String>,
    pub recordings_folder: String,
    /// Path to the Whisper GGML model file to use for transcription.
    pub whisper_model: String,
    /// Use GPU for Whisper transcription
    pub whisper_use_gpu: bool,
    /// Whether to use Ollama to post-process the transcript.
    pub ollama_enabled: bool,
    /// Which Ollama model to use for post-processing.
    pub ollama_model: String,
    /// Ollama host (default: localhost)
    pub ollama_host: String,
    /// Ollama port (default: 11434)
    pub ollama_port: u16,
    /// The person enabled a provider outside this computer (Ajustes → IA local →
    /// "Proveedor remoto"). Off by default: only loopback hosts are used, and even when
    /// on, every request shows the provider, model and exact text first.
    pub ollama_remote_allowed: bool,
    /// Column names of the Jira CSV export: summary, issue type, description, labels.
    pub jira_columns: String,
    /// Use Ollama for STT (alternative to Whisper)
    pub use_ollama_for_stt: bool,
    /// Summary model for Ollama (e.g., llama3.2, gemma4:e2b)
    pub summary_model: String,
    /// Streaming mode: auto, stream, non_stream
    pub summary_stream_mode: String,
    /// Thinking policy: hide_thinking, store_but_hide, show_for_debug
    pub summary_thinking_policy: String,
    /// Default language: es, en
    pub language_default: String,
    /// Hotkey for start/stop recording
    pub hotkey_start_stop: String,
    /// Hotkey for highlight
    pub hotkey_highlight: String,
    /// Custom prompt for Ollama corrections (e.g., correct technical terms)
    pub prompt_correction: String,
    /// Custom prompt for transcript improvement
    pub prompt_transcript: String,
    /// Custom prompt for executive summary
    pub custom_prompt_executive: String,
    /// Custom prompt for tasks summary
    pub custom_prompt_tasks: String,
    /// Custom prompt for decisions summary
    pub custom_prompt_decisions: String,
    /// Visual theme: follow the desktop, light or dark.
    pub theme_mode: ThemeMode,
    /// Interface language (Ajustes → Sistema): follow the system locale, Spanish or
    /// English. Independent of the transcription language.
    pub ui_language: crate::i18n::UiLanguage,
    /// The first-run assistant was finished or skipped.
    pub onboarding_completed: bool,
    /// Version of the Terms of Use the person accepted (see [`crate::terms`]); `None`
    /// in settings written before the terms were shown: not accepted.
    pub terms_version: Option<String>,
    /// When the terms were accepted (RFC 3339, UTC).
    pub terms_accepted_at: Option<String>,
    /// What a recording captures: microphone and/or system output.
    pub capture_mode: crate::capture::CaptureMode,
    /// The user accepted recording the system output (asked once to people who
    /// recorded only the microphone with older versions).
    pub system_capture_confirmed: bool,
    /// Record the monitor of whatever output is the default when recording starts,
    /// instead of the chosen one ("Opciones avanzadas").
    pub follow_default_output: bool,
    /// Last origin declared in "Nueva grabación" (Google Meet, Zoom…).
    pub last_source_app: Option<String>,
    /// When the system tray icon is shown (Ajustes → Sistema).
    pub tray_icon_mode: crate::tray_model::TrayIconMode,
    /// Live visualization of each track while recording ("Onda / Espectro").
    pub live_view: crate::capture::analysis::LiveView,
    /// "Reducir movimiento" (Ajustes → Sistema): numbers instead of animated bars.
    pub reduce_motion: bool,
    /// "Voz más clara" (Ajustes → Audio): equalizer on the microphone track of the
    /// listening mix (raw tracks are never changed).
    pub voice_clarity: bool,
    /// Interface scale (1.0 = 100 %), Ajustes → Sistema.
    pub ui_scale: f32,
    /// When a finished recording is converted to text.
    pub transcribe_when: crate::settings_store::TranscribeWhen,
    /// Names and terms passed to Whisper as its initial prompt ("Glosario").
    pub glossary: String,
    /// Context window for the local AI in tokens (0 = what the model says).
    pub ollama_context: u32,
    /// Time limit of one local AI request, in seconds.
    pub ollama_timeout_secs: u64,
    /// AI results created automatically once the transcript exists (empty = manual).
    pub auto_artifacts: Vec<String>,
    /// Days a recording stays in the trash before it is deleted (0 = never).
    pub trash_retention_days: u32,
    /// Which AI writes the notes. `None` in files of older versions: see
    /// [`AppSettings::ai_provider`].
    pub ai_provider: Option<crate::settings_store::AiProvider>,
    /// Catalog id of the integrated model (empty = the recommended one).
    pub embedded_model: String,
    /// Run the integrated AI on the processor only (Ajustes → IA).
    pub embedded_cpu_only: bool,
    /// Local OpenAI-compatible server: host, port and model. Its optional key is in
    /// the keyring ([`crate::credentials`]); `openai_key_ref` names it.
    pub openai_host: String,
    pub openai_port: u16,
    /// Only read from files of older versions (moved to the keyring at start-up and
    /// never written again).
    #[serde(skip_serializing)]
    pub openai_api_key: String,
    pub openai_model: String,
    /// Keyring account of the local server's key (empty = none). Never the key itself.
    pub openai_key_ref: String,
    /// Remote OpenAI-compatible server: API base (`https://…/v1`), model and the
    /// keyring account of its key (bound to the host).
    pub remote_base_url: String,
    pub remote_model: String,
    pub remote_key_ref: String,
    /// Hosts the person confirmed for sending meeting text ("the transcript text will
    /// be sent to <host>").
    pub remote_approved_hosts: Vec<String>,
    /// Destinations meeting text goes to without the per-send dialog ("Enviar siempre
    /// a este proveedor"); revoked in Ajustes → IA.
    pub remote_send_without_asking: Vec<String>,
    /// OpenRouter: model and keyring account of its key.
    pub openrouter_model: String,
    pub openrouter_key_ref: String,
    /// Sign in with ChatGPT: model, keyring account of the session, the `client_id`
    /// issued to Scrivano (kept after sign-out, as documented), the opaque id of this
    /// computer and whether the first-sign-in notice was dismissed.
    pub chatgpt_model: String,
    pub chatgpt_session_ref: String,
    pub chatgpt_client_id: String,
    pub chatgpt_host_id: String,
    pub chatgpt_welcome_seen: bool,
    /// Keyboard shortcuts changed by the person (`action id` → `"Ctrl+Shift+R"`).
    pub shortcuts: std::collections::BTreeMap<String, String>,
    /// "Integración con el navegador" (Ajustes → Sistema): listen for the Scrivano
    /// browser extension (Google Meet). Off by default; Scrivano never depends on it.
    pub browser_integration: bool,
    /// Start and finish recordings automatically for Meet calls (needs
    /// `browser_integration`). Off by default.
    pub meet_auto_record: bool,
    /// Keys written by newer versions: kept untouched when saving.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Default for AppSettings {
    fn default() -> Self {
        let recordings_folder = std::env::var("HOME")
            .map(|h| format!("{}/Scrivano/recordings", h))
            .unwrap_or_else(|_| "recordings".to_string());

        // The best installed model, else where the recommended one will be downloaded.
        let whisper_model = crate::models::ModelStore::from_env()
            .choose_speech_model(std::path::Path::new(""))
            .to_string_lossy()
            .into_owned();

        Self {
            input_device_id: None,
            output_device_id: None,
            recordings_folder,
            whisper_model,
            whisper_use_gpu: true,
            ollama_enabled: false,
            ollama_model: String::new(),
            ollama_host: "localhost".to_string(),
            ollama_port: 11434,
            ollama_remote_allowed: false,
            jira_columns: crate::export::JiraColumns::default().to_setting(),
            use_ollama_for_stt: false,
            summary_model: "llama3.2".to_string(),
            summary_stream_mode: "auto".to_string(),
            summary_thinking_policy: "hide_thinking".to_string(),
            language_default: "es".to_string(),
            hotkey_start_stop: "Ctrl+Shift+R".to_string(),
            hotkey_highlight: "Ctrl+Shift+H".to_string(),
            prompt_correction: String::new(),
            prompt_transcript: String::new(),
            custom_prompt_executive: String::new(),
            custom_prompt_tasks: String::new(),
            custom_prompt_decisions: String::new(),
            theme_mode: ThemeMode::default(),
            ui_language: crate::i18n::UiLanguage::default(),
            onboarding_completed: false,
            terms_version: None,
            terms_accepted_at: None,
            capture_mode: crate::capture::CaptureMode::default(),
            system_capture_confirmed: false,
            follow_default_output: false,
            last_source_app: None,
            tray_icon_mode: crate::tray_model::TrayIconMode::default(),
            live_view: crate::capture::analysis::LiveView::default(),
            reduce_motion: false,
            voice_clarity: false,
            ui_scale: 1.0,
            transcribe_when: crate::settings_store::TranscribeWhen::default(),
            glossary: String::new(),
            ollama_context: 0,
            ollama_timeout_secs: 600,
            auto_artifacts: ["executive", "tasks", "decisions"]
                .map(String::from)
                .to_vec(),
            trash_retention_days: 0,
            ai_provider: None,
            embedded_model: String::new(),
            embedded_cpu_only: false,
            openai_host: "127.0.0.1".to_string(),
            openai_port: 8080,
            openai_api_key: String::new(),
            openai_model: String::new(),
            openai_key_ref: String::new(),
            remote_base_url: String::new(),
            remote_model: String::new(),
            remote_key_ref: String::new(),
            remote_approved_hosts: Vec::new(),
            remote_send_without_asking: Vec::new(),
            openrouter_model: String::new(),
            openrouter_key_ref: String::new(),
            chatgpt_model: String::new(),
            chatgpt_session_ref: String::new(),
            chatgpt_client_id: String::new(),
            chatgpt_host_id: String::new(),
            chatgpt_welcome_seen: false,
            shortcuts: std::collections::BTreeMap::new(),
            browser_integration: false,
            meet_auto_record: false,
            extra: toml::Table::new(),
        }
    }
}

impl AppSettings {
    /// The AI provider in use. Files of older versions have none: people who had
    /// Ollama turned on keep it; everyone else (and new installs) gets the integrated AI.
    pub fn ai_provider(&self) -> crate::settings_store::AiProvider {
        use crate::settings_store::AiProvider;
        match self.ai_provider {
            Some(provider) => provider,
            None if self.ollama_enabled => AiProvider::Ollama,
            None => AiProvider::Embedded,
        }
    }

    /// The integrated model chosen, else the recommended one.
    pub fn embedded_model(&self) -> &'static crate::models::CatalogModel {
        use crate::models::catalog::{by_id, recommended};
        use crate::models::ModelKind;
        by_id(self.embedded_model.trim())
            .filter(|m| m.kind() == ModelKind::Text)
            .unwrap_or_else(|| recommended(ModelKind::Text))
    }

    pub fn load() -> Self {
        let env = crate::snap_paths::SnapEnv::from_env();
        let (mut settings, rebased) = Self::load_rebased(&Self::config_path(), env.as_ref());
        if rebased {
            // Keep the file in step so other readers see the current revision too.
            if let Err(e) = settings.save() {
                eprintln!("[settings] No se pudieron guardar las rutas actualizadas: {e:#}");
            }
        }

        // A saved model that no longer exists (reinstall, deleted file) gives way to the
        // best installed one; older locations still count (they are used in place).
        let chosen = crate::models::ModelStore::from_env()
            .choose_speech_model(std::path::Path::new(&settings.whisper_model))
            .to_string_lossy()
            .into_owned();
        if chosen != settings.whisper_model {
            eprintln!(
                "[settings] modelo '{}' no encontrado, se usa '{}'",
                settings.whisper_model, chosen
            );
            settings.whisper_model = chosen;
        }

        settings
    }

    /// [`AppSettings::load_from`], then moves stored paths that point into an older snap
    /// revision folder to the current one (see [`crate::snap_paths`]): the recordings
    /// folder always (older revisions are read-only), the Whisper model when its copy in
    /// the current revision exists or the old file is gone (same rule as the database). Returns whether anything changed.
    pub fn load_rebased(
        path: &std::path::Path,
        env: Option<&crate::snap_paths::SnapEnv>,
    ) -> (Self, bool) {
        let mut settings = Self::load_from(path);
        let Some(env) = env else {
            return (settings, false);
        };
        let mut changed = false;
        if let Some(folder) = crate::snap_paths::rebased_str(&settings.recordings_folder, env) {
            settings.recordings_folder = folder;
            changed = true;
        }
        if let Some(model) = crate::snap_paths::rebased_str(&settings.whisper_model, env) {
            let old = std::path::Path::new(&settings.whisper_model);
            if std::path::Path::new(&model).exists() || !old.exists() {
                settings.whisper_model = model;
                changed = true;
            }
        }
        (settings, changed)
    }

    /// Reads `path` (defaults when missing or unreadable). Invalid values are replaced
    /// by their defaults so they are never used nor saved again.
    pub fn load_from(path: &std::path::Path) -> Self {
        let settings = std::fs::read_to_string(path)
            .ok()
            .and_then(|content| toml::from_str::<Self>(&content).ok())
            .unwrap_or_default();
        crate::settings_store::sanitize(settings)
    }

    /// Validates and writes `settings.toml` atomically.
    ///
    /// # Errors
    /// Invalid values (nothing is written) or an I/O error (the old file stays).
    pub fn save(&self) -> anyhow::Result<()> {
        self.save_to(&Self::config_path())
    }

    /// [`AppSettings::save`] to another file (tests, sandboxes).
    pub fn save_to(&self, path: &std::path::Path) -> anyhow::Result<()> {
        if let Some(issue) = crate::settings_store::validate(self).into_iter().next() {
            anyhow::bail!("{}", issue.message);
        }
        let content = toml::to_string_pretty(self)?;
        crate::settings_store::atomic_write(path, content.as_bytes())?;
        Ok(())
    }

    /// Folder of `settings.toml` (the database and prompts live there too).
    pub fn config_dir() -> std::path::PathBuf {
        Self::config_path()
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default()
    }

    fn config_path() -> std::path::PathBuf {
        std::env::var("HOME")
            .map(|h| format!("{}/.config/Scrivano/settings.toml", h))
            .unwrap_or_else(|_| "settings.toml".to_string())
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_store::AiProvider;

    #[test]
    fn existing_ollama_users_keep_ollama_and_new_installs_get_the_integrated_ai() {
        let tmp = tempfile::tempdir().expect("tmp");
        let path = tmp.path().join("settings.toml");
        std::fs::write(
            &path,
            "ollama_enabled = true\nollama_model = \"qwen2.5:7b\"\n",
        )
        .expect("write");
        let old = AppSettings::load_from(&path);
        assert_eq!(old.ai_provider, None);
        assert_eq!(old.ai_provider(), AiProvider::Ollama);

        std::fs::write(&path, "ollama_enabled = false\n").expect("write");
        assert_eq!(
            AppSettings::load_from(&path).ai_provider(),
            AiProvider::Embedded
        );
        assert_eq!(AppSettings::default().ai_provider(), AiProvider::Embedded);

        let chosen = AppSettings {
            ai_provider: Some(AiProvider::OpenAiCompatible),
            ollama_enabled: true,
            ..AppSettings::default()
        };
        chosen.save_to(&path).expect("save");
        let back = AppSettings::load_from(&path);
        assert_eq!(back.ai_provider(), AiProvider::OpenAiCompatible);
        assert_eq!(back.openai_host, "127.0.0.1");
    }

    #[test]
    fn browser_integration_is_off_by_default_and_for_older_files() {
        let defaults = AppSettings::default();
        assert!(!defaults.browser_integration);
        assert!(!defaults.meet_auto_record);
        let tmp = tempfile::tempdir().expect("tmp");
        let path = tmp.path().join("settings.toml");
        std::fs::write(&path, "ollama_enabled = false\n").expect("write");
        let old = AppSettings::load_from(&path);
        assert!(!old.browser_integration && !old.meet_auto_record);
        let on = AppSettings {
            browser_integration: true,
            meet_auto_record: true,
            ..AppSettings::default()
        };
        on.save_to(&path).expect("save");
        let back = AppSettings::load_from(&path);
        assert!(back.browser_integration && back.meet_auto_record);
    }

    #[test]
    fn the_integrated_model_defaults_to_the_recommended_text_model() {
        let mut s = AppSettings::default();
        assert_eq!(s.embedded_model().id, "qwen3.5-4b-q4_k_m");
        s.embedded_model = "qwen3.5-2b-q4_k_m".into();
        assert_eq!(s.embedded_model().id, "qwen3.5-2b-q4_k_m");
        s.embedded_model = "whisper-small-q5_1".into();
        assert_eq!(
            s.embedded_model().id,
            "qwen3.5-4b-q4_k_m",
            "speech models are not text models"
        );
    }

    #[test]
    fn parse_input_devices_filters_monitors() {
        let output = "0\talsa_input.usb-Mic-00.analog-stereo\tmodule-alsa-card.c\t...\n1\talsa_output.pci-0000_00_1f.3.analog-stereo.monitor\tmodule-alsa-card.c\t...\n";
        let devices = parse_input_devices(output);

        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "alsa_input.usb-Mic-00.analog-stereo");
        assert_eq!(devices[0].id, "alsa_input.usb-Mic-00.analog-stereo");
        assert!(devices[0].is_input);
    }

    #[test]
    fn parse_output_devices_keys_outputs_by_sink_name() {
        let output = "0\talsa_output.pci-0000_00_1f.3.analog-stereo\tmodule-alsa-card.c\t...\n1\tbluez_output.XX_XX_XX_XX_XX_XX.a2dp-sink\tmodule-bluez5-device.c\t...\n";
        let devices = parse_output_devices(output);

        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].id, "alsa_output.pci-0000_00_1f.3.analog-stereo");
        assert_eq!(devices[1].id, "bluez_output.XX_XX_XX_XX_XX_XX.a2dp-sink");
        assert_eq!(
            devices[0].monitor_source, None,
            "never built by appending a suffix"
        );
        assert!(!devices[0].is_input);
    }

    #[test]
    fn monitor_sources_come_from_what_the_server_reports() {
        let output = "Sink #0\n\tName: alsa_output.usb-GS3\n\tDescription: Auriculares GS3\n\tMonitor Source: alsa_output.usb-GS3.monitor\nSink #1\n\tName: virtual\n\tMonitor Source: virtual-capture\n";
        let map = parse_monitor_sources(output);
        assert_eq!(
            map.get("virtual").map(String::as_str),
            Some("virtual-capture")
        );
        assert_eq!(map.len(), 2);
        let probe = AudioProbe {
            outputs: vec![AudioDevice {
                id: "virtual".into(),
                monitor_source: Some("virtual-capture".into()),
                ..AudioDevice::default()
            }],
            ..AudioProbe::default()
        };
        assert_eq!(probe.monitor_of("virtual"), Some("virtual-capture"));
        assert_eq!(probe.monitor_of("other"), None);
    }

    #[test]
    fn descriptive_names_add_the_bus_once() {
        assert_eq!(
            descriptive_name("MV-SILICON GS3", Some("usb")),
            "MV-SILICON GS3 · USB"
        );
        assert_eq!(
            descriptive_name("Micrófono USB", Some("usb")),
            "Micrófono USB"
        );
        assert_eq!(
            descriptive_name("Audio interno Estéreo analógico", Some("pci")),
            "Audio interno Estéreo analógico · Integrado"
        );
        assert_eq!(descriptive_name(" Virtual ", None), "Virtual");
        assert_eq!(descriptive_name("X", Some("weird")), "X");
    }

    #[test]
    fn saved_device_accepts_legacy_monitor_ids() {
        let devices = vec![
            AudioDevice {
                id: "alsa_output.a".into(),
                ..AudioDevice::default()
            },
            AudioDevice {
                id: "alsa_output.b".into(),
                ..AudioDevice::default()
            },
        ];
        assert_eq!(saved_device_index(&devices, Some("alsa_output.b")), Some(1));
        assert_eq!(
            saved_device_index(&devices, Some("alsa_output.b.monitor")),
            Some(1)
        );
        assert_eq!(saved_device_index(&devices, Some("gone")), None);
        assert_eq!(saved_device_index(&devices, None), None);
    }

    #[test]
    fn capture_settings_default_to_both_tracks_and_load_from_old_files() {
        let old = "recordings_folder = \"/tmp/rec\"\n";
        let settings: AppSettings = toml::from_str(old).expect("old settings must load");
        assert_eq!(
            settings.capture_mode,
            crate::capture::CaptureMode::MicAndSystem
        );
        assert!(!settings.system_capture_confirmed);
        assert!(!settings.follow_default_output);
        let mine = AppSettings {
            capture_mode: crate::capture::CaptureMode::MicOnly,
            last_source_app: Some("Zoom".into()),
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&mine).expect("serialize");
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert_eq!(back.capture_mode, crate::capture::CaptureMode::MicOnly);
        assert_eq!(back.last_source_app.as_deref(), Some("Zoom"));
    }

    #[test]
    fn parse_short_list_name_supports_whitespace_format() {
        let line = "0 alsa_input.usb-Mic-00.analog-stereo module-alsa-card.c s16le 2ch 48000Hz";
        assert_eq!(
            parse_short_list_name(line),
            Some("alsa_input.usb-Mic-00.analog-stereo")
        );
    }

    #[test]
    fn parse_default_from_info_extracts_values() {
        let info = "Server String: /run/user/1000/pulse/native\nDefault Sink: alsa_output.pci-0000_00_1f.3.analog-stereo\nDefault Source: alsa_input.usb-Mic-00.analog-stereo\n";

        assert_eq!(
            parse_default_from_info(info, "Default Sink").as_deref(),
            Some("alsa_output.pci-0000_00_1f.3.analog-stereo")
        );
        assert_eq!(
            parse_default_from_info(info, "Default Source").as_deref(),
            Some("alsa_input.usb-Mic-00.analog-stereo")
        );
    }

    #[test]
    fn settings_from_older_versions_load_with_default_theme() {
        // A file written before `theme_mode` existed, with only some keys present.
        let old = "recordings_folder = \"/tmp/rec\"\nollama_enabled = true\n";
        let settings: AppSettings = toml::from_str(old).expect("old settings must load");
        assert_eq!(settings.recordings_folder, "/tmp/rec");
        assert!(settings.ollama_enabled);
        assert_eq!(settings.theme_mode, ThemeMode::System);
    }

    #[test]
    fn parse_descriptions_maps_names_to_friendly_text() {
        let output = "Source #0\n\tState: SUSPENDED\n\tName: alsa_input.usb-Mic-00.analog-stereo\n\tDescription: Micrófono USB\n\tDriver: x\nSource #1\n\tName: alsa_output.pci.analog-stereo.monitor\n\tDescription: Monitor of Altavoces\n";
        let map = parse_descriptions(output);
        assert_eq!(
            map.get("alsa_input.usb-Mic-00.analog-stereo")
                .map(String::as_str),
            Some("Micrófono USB")
        );
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn apply_descriptions_renames_known_devices_and_keeps_ids() {
        let mut devices = vec![
            AudioDevice {
                name: "alsa_output.pci.analog-stereo".into(),
                id: "alsa_output.pci.analog-stereo".into(),
                ..AudioDevice::default()
            },
            AudioDevice {
                name: "bluez_output.x".into(),
                id: "bluez_output.x".into(),
                ..AudioDevice::default()
            },
        ];
        let mut map = HashMap::new();
        map.insert(
            "alsa_output.pci.analog-stereo".to_string(),
            "Altavoces integrados".to_string(),
        );
        apply_descriptions(&mut devices, &map);
        assert_eq!(devices[0].name, "Altavoces integrados");
        assert_eq!(devices[0].id, "alsa_output.pci.analog-stereo");
        assert_eq!(
            devices[1].name, "bluez_output.x",
            "unknown devices keep their name"
        );
    }

    #[test]
    fn fallbacks_add_a_single_default_device_only_when_empty() {
        let inputs = with_input_fallback(Vec::new());
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].id, "default");
        let outputs = with_output_fallback(Vec::new());
        assert_eq!(outputs[0].id, "default");
        assert_eq!(
            outputs[0].monitor_source.as_deref(),
            Some("@DEFAULT_MONITOR@")
        );
        let real = vec![AudioDevice {
            name: "Mic".into(),
            id: "mic".into(),
            is_input: true,
            ..AudioDevice::default()
        }];
        assert_eq!(with_input_fallback(real.clone()), real);
    }

    #[test]
    fn terms_acceptance_persists_and_old_settings_are_not_accepted() {
        let old = "recordings_folder = \"/tmp/rec\"\nonboarding_completed = true\n";
        let settings: AppSettings = toml::from_str(old).expect("old settings must load");
        assert_eq!(settings.terms_version, None);
        assert_eq!(settings.terms_accepted_at, None);
        assert!(!crate::terms::may_record(settings.terms_version.as_deref()));
        let (version, at) = crate::terms::acceptance_now();
        let accepted = AppSettings {
            terms_version: Some(version.clone()),
            terms_accepted_at: Some(at.clone()),
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&accepted).expect("serialize");
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert_eq!(back.terms_version.as_deref(), Some(version.as_str()));
        assert_eq!(back.terms_accepted_at.as_deref(), Some(at.as_str()));
        assert!(crate::terms::may_record(back.terms_version.as_deref()));
        // An older accepted version must be accepted again.
        let older: AppSettings = toml::from_str("terms_version = \"2020-01-01\"\n").expect("load");
        assert!(!crate::terms::may_record(older.terms_version.as_deref()));
    }

    #[test]
    fn settings_without_onboarding_flag_start_the_assistant() {
        let old = "recordings_folder = \"/tmp/rec\"\n";
        let settings: AppSettings = toml::from_str(old).expect("old settings must load");
        assert!(!settings.onboarding_completed);
        let done = AppSettings {
            onboarding_completed: true,
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&done).expect("serialize");
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert!(back.onboarding_completed);
    }

    #[test]
    fn ui_language_round_trips_and_old_files_follow_the_system() {
        let old: AppSettings =
            toml::from_str("recordings_folder = \"/tmp/rec\"\n").expect("old settings");
        assert_eq!(old.ui_language, crate::i18n::UiLanguage::System);
        for value in [crate::i18n::UiLanguage::En, crate::i18n::UiLanguage::Es] {
            let settings = AppSettings {
                ui_language: value,
                ..AppSettings::default()
            };
            let text = toml::to_string_pretty(&settings).expect("serialize");
            let back: AppSettings = toml::from_str(&text).expect("deserialize");
            assert_eq!(back.ui_language, value);
        }
        let english: AppSettings = toml::from_str("ui_language = \"en\"\n").expect("parse");
        assert_eq!(english.ui_language, crate::i18n::UiLanguage::En);
    }

    #[test]
    fn theme_mode_round_trips_through_settings_toml() {
        let settings = AppSettings {
            theme_mode: ThemeMode::Light,
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&settings).expect("serialize");
        assert!(text.contains("theme_mode = \"light\""));
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert_eq!(back.theme_mode, ThemeMode::Light);
    }

    #[test]
    fn live_view_and_reduced_motion_round_trip_and_default_off() {
        let old: AppSettings =
            toml::from_str("recordings_folder = \"/tmp/rec\"\n").expect("old settings");
        assert_eq!(old.live_view, crate::capture::analysis::LiveView::Waveform);
        assert!(!old.reduce_motion);
        let settings = AppSettings {
            live_view: crate::capture::analysis::LiveView::Spectrum,
            reduce_motion: true,
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&settings).expect("serialize");
        assert!(text.contains("live_view = \"spectrum\""));
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert_eq!(back.live_view, crate::capture::analysis::LiveView::Spectrum);
        assert!(back.reduce_motion);
    }

    #[test]
    fn destinations_sent_to_without_asking_default_empty_and_round_trip() {
        let old: AppSettings =
            toml::from_str("recordings_folder = \"/tmp/rec\"\n").expect("old settings");
        assert!(old.remote_send_without_asking.is_empty());
        let settings = AppSettings {
            remote_send_without_asking: vec!["ChatGPT (api.openai.com)".to_string()],
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&settings).expect("serialize");
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert_eq!(
            back.remote_send_without_asking,
            ["ChatGPT (api.openai.com)"]
        );
    }

    #[test]
    fn voice_clarity_defaults_off_and_round_trips() {
        let old: AppSettings =
            toml::from_str("recordings_folder = \"/tmp/rec\"\n").expect("old settings");
        assert!(!old.voice_clarity);
        let settings = AppSettings {
            voice_clarity: true,
            ..AppSettings::default()
        };
        let text = toml::to_string_pretty(&settings).expect("serialize");
        assert!(text.contains("voice_clarity = true"), "{text}");
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert!(back.voice_clarity);
    }

    #[test]
    fn unknown_keys_from_newer_versions_survive_a_save() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "recordings_folder = \"/tmp/rec\"\nfuture_flag = 7\n\n[future_table]\nk = \"v\"\n",
        )
        .expect("seed");
        let mut settings = AppSettings::load_from(&path);
        settings.reduce_motion = true;
        settings.save_to(&path).expect("save");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("future_flag = 7"), "{text}");
        assert!(text.contains("[future_table]"), "{text}");
        let back = AppSettings::load_from(&path);
        assert!(back.reduce_motion);
        assert_eq!(
            back.extra.get("future_flag"),
            Some(&toml::Value::Integer(7))
        );
    }

    #[test]
    fn invalid_settings_are_never_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        let good = AppSettings {
            recordings_folder: "/tmp/rec".into(),
            ..AppSettings::default()
        };
        good.save_to(&path).expect("valid save");
        let before = std::fs::read_to_string(&path).expect("read");
        let bad = AppSettings {
            ui_scale: 9.0,
            ..good.clone()
        };
        assert!(bad.save_to(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), before);
    }

    #[test]
    fn invalid_values_in_the_file_load_as_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "recordings_folder = \"/tmp/rec\"\nui_scale = 12.0\nollama_timeout_secs = 1\n\
             glossary = \"Laura\"\n",
        )
        .expect("seed");
        let s = AppSettings::load_from(&path);
        assert_eq!(s.ui_scale, 1.0);
        assert_eq!(s.ollama_timeout_secs, 600);
        assert_eq!(s.glossary, "Laura");
    }

    #[test]
    fn new_settings_round_trip_with_their_defaults() {
        let old: AppSettings =
            toml::from_str("recordings_folder = \"/tmp/rec\"\n").expect("old settings");
        assert_eq!(old.ui_scale, 1.0);
        assert_eq!(
            old.transcribe_when,
            crate::settings_store::TranscribeWhen::OnFinish
        );
        assert_eq!(old.auto_artifacts, vec!["executive", "tasks", "decisions"]);
        assert_eq!(old.trash_retention_days, 0, "auto-purge is off by default");
        let mut s = old.clone();
        s.transcribe_when = crate::settings_store::TranscribeWhen::Manual;
        s.shortcuts.insert("add_marker".into(), "Ctrl+Alt+M".into());
        s.auto_artifacts = vec![];
        let text = toml::to_string_pretty(&s).expect("serialize");
        let back: AppSettings = toml::from_str(&text).expect("deserialize");
        assert_eq!(
            back.transcribe_when,
            crate::settings_store::TranscribeWhen::Manual
        );
        assert_eq!(
            back.shortcuts.get("add_marker").map(String::as_str),
            Some("Ctrl+Alt+M")
        );
        assert!(back.auto_artifacts.is_empty());
    }

    #[test]
    fn loading_rebases_paths_of_an_old_snap_revision() {
        use crate::snap_paths::SnapEnv;
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let env = SnapEnv {
            real_home: home.clone(),
            name: "scrivano".into(),
            user_data: home.join("snap/scrivano/x4"),
        };
        let model = env.user_data.join("models/m.bin");
        std::fs::create_dir_all(model.parent().expect("parent")).expect("mkdir");
        std::fs::write(&model, b"x").expect("model");
        // The old revision still has its copy (snapd keeps a few): the current wins.
        let old_model = home.join("snap/scrivano/x3/models/m.bin");
        std::fs::create_dir_all(old_model.parent().expect("parent")).expect("mkdir");
        std::fs::write(&old_model, b"x").expect("old model");
        let path = dir.path().join("settings.toml");
        let old = home.join("snap/scrivano/14");
        std::fs::write(
            &path,
            format!(
                "recordings_folder = \"{}/Scrivano/recordings\"\n\
                 whisper_model = \"{}/models/m.bin\"\n",
                old.display(),
                home.join("snap/scrivano/x3").display()
            ),
        )
        .expect("write");

        let (settings, changed) = AppSettings::load_rebased(&path, Some(&env));
        assert!(changed);
        assert_eq!(
            settings.recordings_folder,
            env.user_data.join("Scrivano/recordings").to_string_lossy()
        );
        assert_eq!(settings.whisper_model, model.to_string_lossy());

        // Outside a snap nothing changes.
        let (plain, changed) = AppSettings::load_rebased(&path, None);
        assert!(!changed);
        assert_eq!(
            plain.recordings_folder,
            format!("{}/Scrivano/recordings", old.display())
        );
    }
}
