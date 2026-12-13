//! Safe persistence and validation of the settings files (spec §3 "Ajustes").
//!
//! - Files are written atomically: a temporary file in the same folder, `fsync`, then
//!   `rename` over the old one (and an `fsync` of the folder), so a crash or a full disk
//!   never leaves a half-written `settings.toml`.
//! - Invalid values are never saved: [`validate`] lists what is wrong in plain Spanish
//!   and [`AppSettings::save`](crate::audio_devices::AppSettings::save) refuses them.
//! - The settings screen edits a draft. [`merge_draft`] applies only what the draft
//!   changed on top of the current settings (which other parts of the app may have
//!   updated meanwhile), key by key.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audio_devices::AppSettings;

/// Writes `bytes` to `path` atomically (temp file + fsync + rename + folder fsync).
///
/// # Errors
/// Any I/O error; the previous file is then left untouched and the temp file removed.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("settings");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{name}.tmp-{}-{nanos}", std::process::id()));
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // Make the rename itself durable (best effort: some filesystems refuse it).
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// When a finished recording is converted to text.
/// Which AI writes titles, summaries, tasks and decisions (Ajustes → IA).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProvider {
    /// The model built into Scrivano (llama.cpp sidecar), downloaded on demand.
    Embedded,
    /// An Ollama server on this computer.
    Ollama,
    /// A local server with the OpenAI chat API (llama-server, LM Studio…).
    OpenAiCompatible,
    /// A server outside this computer with the OpenAI chat API (https + API key).
    RemoteOpenAi,
    /// OpenRouter (API key or "Sign in with OpenRouter").
    OpenRouter,
    /// The person's ChatGPT plan through "Sign in with ChatGPT".
    ChatGpt,
}

impl AiProvider {
    pub const ALL: [AiProvider; 6] = [
        AiProvider::Embedded,
        AiProvider::Ollama,
        AiProvider::OpenAiCompatible,
        AiProvider::RemoteOpenAi,
        AiProvider::OpenRouter,
        AiProvider::ChatGpt,
    ];

    /// `true` when meeting text leaves this computer with this provider.
    pub fn is_remote(self) -> bool {
        matches!(
            self,
            AiProvider::RemoteOpenAi | AiProvider::OpenRouter | AiProvider::ChatGpt
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            AiProvider::Embedded => {
                tr!(es: "IA integrada (recomendada)", en: "Integrated AI (recommended)")
            }
            AiProvider::Ollama => "Ollama",
            AiProvider::OpenAiCompatible => tr!(
                es: "Servidor local compatible con OpenAI",
                en: "Local OpenAI-compatible server",
            ),
            AiProvider::RemoteOpenAi => tr!(
                es: "Servidor remoto (compatible con OpenAI)",
                en: "Remote server (OpenAI-compatible)",
            ),
            AiProvider::OpenRouter => "OpenRouter",
            AiProvider::ChatGpt => tr!(es: "Tu plan de ChatGPT", en: "Your ChatGPT plan"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            AiProvider::Embedded => tr!(
                es: "Funciona dentro de Scrivano: solo hay que descargar un modelo una vez. \
                 Usa la tarjeta gráfica si la hay y, si no, el procesador.",
                en: "Runs inside Scrivano: you only download a model once. It uses the \
                 graphics card if there is one, otherwise the processor.",
            ),
            AiProvider::Ollama => tr!(
                es: "Usa los modelos que ya tienes instalados en Ollama.",
                en: "Uses the models you already have installed in Ollama.",
            ),
            AiProvider::OpenAiCompatible => tr!(
                es: "Para quien ya usa llama-server, LM Studio u otro servidor en este equipo.",
                en: "For people who already use llama-server, LM Studio or another server on \
                 this computer.",
            ),
            AiProvider::RemoteOpenAi => tr!(
                es: "Un servicio en internet con tu clave de API. El texto de la reunión sale \
                 de este equipo hacia ese servidor.",
                en: "An online service with your API key. The meeting text leaves this \
                 computer for that server.",
            ),
            AiProvider::OpenRouter => tr!(
                es: "Muchos modelos con una sola cuenta. El texto de la reunión sale de este \
                 equipo hacia OpenRouter y el proveedor del modelo.",
                en: "Many models with one account. The meeting text leaves this computer for \
                 OpenRouter and the model's provider.",
            ),
            AiProvider::ChatGpt => tr!(
                es: "Inicia sesión con ChatGPT y usa tu plan. El texto de la reunión sale de \
                 este equipo hacia OpenAI.",
                en: "Sign in with ChatGPT and use your plan. The meeting text leaves this \
                 computer for OpenAI.",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscribeWhen {
    /// Right after the audio is saved (default).
    #[default]
    OnFinish,
    /// Only when the person asks ("Transcribir" in the recording).
    Manual,
}

impl TranscribeWhen {
    pub const ALL: [TranscribeWhen; 2] = [TranscribeWhen::OnFinish, TranscribeWhen::Manual];

    pub fn label(self) -> &'static str {
        match self {
            TranscribeWhen::OnFinish => {
                tr!(es: "Al finalizar la grabación", en: "When the recording ends")
            }
            TranscribeWhen::Manual => tr!(es: "Solo cuando lo pida", en: "Only when I ask"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            TranscribeWhen::OnFinish => tr!(
                es: "Prioriza la captura de audio y convierte la voz en texto al terminar.",
                en: "Puts audio capture first and turns speech into text when it ends.",
            ),
            TranscribeWhen::Manual => tr!(
                es: "El audio se guarda y tú decides cuándo pasarlo a texto.",
                en: "The audio is saved and you decide when to turn it into text.",
            ),
        }
    }
}

/// Spoken languages offered for transcription (`auto` lets Whisper detect it). The
/// names are the Spanish reference: show them through [`language_label`], which follows
/// the interface language.
pub const LANGUAGES: [(&str, &str); 8] = [
    ("es", "Español"),                    // i18n-ignore
    ("auto", "Detectar automáticamente"), // i18n-ignore
    ("en", "Inglés"),                     // i18n-ignore
    ("pt", "Portugués"),                  // i18n-ignore
    ("fr", "Francés"),                    // i18n-ignore
    ("de", "Alemán"),                     // i18n-ignore
    ("it", "Italiano"),                   // i18n-ignore
    ("ca", "Catalán"),                    // i18n-ignore
];

/// Name shown for a language code, in the interface language (the code itself when
/// unknown).
pub fn language_label(code: &str) -> &str {
    match code {
        "es" => tr!(es: "Español", en: "Spanish"),
        "auto" => tr!(es: "Detectar automáticamente", en: "Detect automatically"),
        "en" => tr!(es: "Inglés", en: "English"),
        "pt" => tr!(es: "Portugués", en: "Portuguese"),
        "fr" => tr!(es: "Francés", en: "French"),
        "de" => tr!(es: "Alemán", en: "German"),
        "it" => tr!(es: "Italiano", en: "Italian"),
        "ca" => tr!(es: "Catalán", en: "Catalan"),
        other => other,
    }
}

/// AI results that can be created automatically after the transcript.
pub const AUTO_ARTIFACT_KEYS: [&str; 5] = ["executive", "complete", "tasks", "decisions", "jira"];

/// UI scale limits (spec P1: 100/150/200 %).
pub const UI_SCALE_MIN: f32 = 0.75;
pub const UI_SCALE_MAX: f32 = 2.0;
/// Scales offered in Ajustes → Sistema.
pub const UI_SCALES: [(f32, &str); 6] = [
    (0.9, "90 %"),
    (1.0, "100 %"),
    (1.25, "125 %"),
    (1.5, "150 %"),
    (1.75, "175 %"),
    (2.0, "200 %"),
];
/// Context window limits for the local AI (0 = what the model says).
pub const CONTEXT_MIN: u32 = 2_048;
pub const CONTEXT_MAX: u32 = 32_768;
/// Time limit of one AI request, in seconds.
pub const TIMEOUT_MIN: u64 = 30;
pub const TIMEOUT_MAX: u64 = 1_800;
/// Longest glossary passed to Whisper (its prompt is short: ~220 tokens).
pub const GLOSSARY_MAX_CHARS: usize = 600;
/// Longest trash retention offered.
pub const RETENTION_MAX_DAYS: u32 = 365;

/// One invalid value, in plain words (interface language).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsIssue {
    /// Settings key (`ollama_port`, `ui_scale`…).
    pub field: &'static str,
    pub message: String,
}

impl SettingsIssue {
    fn new(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
        }
    }
}

/// Everything that would be wrong to save. Empty = valid.
pub fn validate(s: &AppSettings) -> Vec<SettingsIssue> {
    let mut issues = Vec::new();
    if s.ollama_port == 0 {
        issues.push(SettingsIssue::new(
            "ollama_port",
            tr!(
                es: "El puerto de la IA debe ser un número entre 1 y 65535.",
                en: "The AI port must be a number between 1 and 65535.",
            ),
        ));
    }
    if crate::notebook::llm::check_endpoint(&s.ollama_host, s.ollama_port.max(1), true).is_err() {
        issues.push(SettingsIssue::new(
            "ollama_host",
            tr!(
                es: "La dirección de la IA no es válida: escribe solo un nombre de equipo \
                 o una IP, \
                 por ejemplo «localhost».",
                en: "The AI address isn't valid: type only a computer name or an IP, for \
                 example \"localhost\".",
            ),
        ));
    }
    if s.openai_port == 0
        || crate::notebook::llm::check_endpoint(&s.openai_host, s.openai_port, true).is_err()
    {
        issues.push(SettingsIssue::new(
            "openai_endpoint",
            tr!(
                es: "La dirección del servidor local no es válida: escribe un nombre de \
                 equipo o una \
                 IP (por ejemplo «127.0.0.1») y un puerto entre 1 y 65535.",
                en: "The local server address isn't valid: type a computer name or an IP (for \
                 example \"127.0.0.1\") and a port between 1 and 65535.",
            ),
        ));
    }
    if !s.remote_base_url.trim().is_empty()
        && crate::notebook::remote::parse_base_url(&s.remote_base_url).is_err()
    {
        issues.push(SettingsIssue::new(
            "remote_base_url",
            tr!(
                es: "La dirección del servidor remoto no es válida: debe empezar por https:// \
                 (por ejemplo https://api.ejemplo.com/v1).",
                en: "The remote server address isn't valid: it must start with https:// (for \
                 example https://api.example.com/v1).",
            ),
        ));
    }
    if !(UI_SCALE_MIN..=UI_SCALE_MAX).contains(&s.ui_scale) || !s.ui_scale.is_finite() {
        issues.push(SettingsIssue::new(
            "ui_scale",
            tr!(
                es: "La escala de la interfaz debe estar entre el 75 % y el 200 %.",
                en: "The interface scale must be between 75% and 200%.",
            ),
        ));
    }
    if s.ollama_context != 0 && !(CONTEXT_MIN..=CONTEXT_MAX).contains(&s.ollama_context) {
        issues.push(SettingsIssue::new(
            "ollama_context",
            trf!(
                es: "El contexto debe ser automático o estar entre {CONTEXT_MIN} y {CONTEXT_MAX}.",
                en: "The context must be automatic or between {CONTEXT_MIN} and {CONTEXT_MAX}.",
            ),
        ));
    }
    if !(TIMEOUT_MIN..=TIMEOUT_MAX).contains(&s.ollama_timeout_secs) {
        issues.push(SettingsIssue::new(
            "ollama_timeout_secs",
            trf!(
                es: "El tiempo límite debe estar entre {TIMEOUT_MIN} y {TIMEOUT_MAX} segundos.",
                en: "The time limit must be between {TIMEOUT_MIN} and {TIMEOUT_MAX} seconds.",
            ),
        ));
    }
    if s.glossary.chars().count() > GLOSSARY_MAX_CHARS {
        issues.push(SettingsIssue::new(
            "glossary",
            trf!(
                es: "El glosario es demasiado largo: como mucho {GLOSSARY_MAX_CHARS} caracteres.",
                en: "The glossary is too long: at most {GLOSSARY_MAX_CHARS} characters.",
            ),
        ));
    }
    if !LANGUAGES
        .iter()
        .any(|(code, _)| *code == s.language_default)
    {
        issues.push(SettingsIssue::new(
            "language_default",
            tr!(es: "Elige un idioma de la lista.", en: "Choose a language from the list."),
        ));
    }
    let folder = Path::new(s.recordings_folder.trim());
    if s.recordings_folder.trim().is_empty() || !folder.is_absolute() {
        issues.push(SettingsIssue::new(
            "recordings_folder",
            tr!(
                es: "La carpeta de grabaciones debe ser una ruta completa, por ejemplo \
                 /home/tu-usuario/Scrivano.",
                en: "The recordings folder must be a full path, for example \
                 /home/your-user/Scrivano.",
            ),
        ));
    }
    if s.trash_retention_days > RETENTION_MAX_DAYS {
        issues.push(SettingsIssue::new(
            "trash_retention_days",
            trf!(
                es: "La papelera puede guardar como mucho {RETENTION_MAX_DAYS} días.",
                en: "The trash can keep recordings for at most {RETENTION_MAX_DAYS} days.",
            ),
        ));
    }
    if let Some(unknown) = s
        .auto_artifacts
        .iter()
        .find(|k| !AUTO_ARTIFACT_KEYS.contains(&k.as_str()))
    {
        issues.push(SettingsIssue::new(
            "auto_artifacts",
            trf!(
                es: "Tipo de resultado desconocido: «{unknown}».",
                en: "Unknown result type: \"{unknown}\".",
            ),
        ));
    }
    if let Err(problem) = crate::shortcuts::Keymap::from_overrides(&s.shortcuts) {
        issues.push(SettingsIssue::new("shortcuts", problem));
    }
    issues
}

/// Replaces invalid values with their defaults (used when loading old or hand-edited
/// files, so the app never runs with, or later saves, an invalid value).
pub fn sanitize(mut s: AppSettings) -> AppSettings {
    let defaults = AppSettings::default();
    for issue in validate(&s) {
        match issue.field {
            "ollama_port" => s.ollama_port = defaults.ollama_port,
            "ollama_host" => s.ollama_host = defaults.ollama_host.clone(),
            "openai_endpoint" => {
                s.openai_host = defaults.openai_host.clone();
                s.openai_port = defaults.openai_port;
            }
            "remote_base_url" => s.remote_base_url.clear(),
            "ui_scale" => s.ui_scale = defaults.ui_scale,
            "ollama_context" => s.ollama_context = defaults.ollama_context,
            "ollama_timeout_secs" => s.ollama_timeout_secs = defaults.ollama_timeout_secs,
            "glossary" => {
                s.glossary = s.glossary.chars().take(GLOSSARY_MAX_CHARS).collect();
            }
            "language_default" => s.language_default = defaults.language_default.clone(),
            "recordings_folder" => s.recordings_folder = defaults.recordings_folder.clone(),
            "trash_retention_days" => s.trash_retention_days = RETENTION_MAX_DAYS,
            "auto_artifacts" => s
                .auto_artifacts
                .retain(|k| AUTO_ARTIFACT_KEYS.contains(&k.as_str())),
            "shortcuts" => s.shortcuts.clear(),
            _ => {}
        }
    }
    s
}

fn to_table(s: &AppSettings) -> toml::Table {
    toml::Table::try_from(s).unwrap_or_default()
}

/// `true` when the draft would change something on save.
pub fn differs(baseline: &AppSettings, draft: &AppSettings) -> bool {
    to_table(baseline) != to_table(draft)
}

/// Keys whose value differs between the baseline and the draft.
pub fn changed_keys(baseline: &AppSettings, draft: &AppSettings) -> Vec<String> {
    let base = to_table(baseline);
    let edit = to_table(draft);
    let mut keys: Vec<String> = base.keys().chain(edit.keys()).cloned().collect();
    keys.sort();
    keys.dedup();
    keys.retain(|k| base.get(k) != edit.get(k));
    keys
}

/// Three-way merge: what the draft changed (relative to the baseline it started from)
/// wins; every other key keeps the current value, even if it changed meanwhile (device
/// choices, the live view, the tray mode…).
pub fn merge_draft(
    current: &AppSettings,
    baseline: &AppSettings,
    draft: &AppSettings,
) -> AppSettings {
    let mut merged = to_table(current);
    let edit = to_table(draft);
    for key in changed_keys(baseline, draft) {
        match edit.get(&key) {
            Some(value) => {
                merged.insert(key, value.clone());
            }
            None => {
                merged.remove(&key);
            }
        }
    }
    toml::Value::Table(merged)
        .try_into()
        .unwrap_or_else(|_| current.clone())
}

/// Checks a new recordings folder before using it: absolute, a folder (created when
/// missing) and writable. Returns the cleaned path. Inside a snap, a folder of an older
/// revision becomes the current one, and failures in places the snap rules forbid say
/// so (see [`crate::snap_paths::classify_snap_location`]).
///
/// # Errors
/// A plain-language reason (interface language).
pub fn check_recordings_folder(text: &str) -> Result<PathBuf, String> {
    check_recordings_folder_in(text, crate::snap_paths::SnapEnv::from_env().as_ref())
}

/// [`check_recordings_folder`] with an explicit snap environment (`None` outside a
/// snap).
///
/// # Errors
/// A plain-language reason (interface language).
pub fn check_recordings_folder_in(
    text: &str,
    snap: Option<&crate::snap_paths::SnapEnv>,
) -> Result<PathBuf, String> {
    use crate::snap_paths::{classify_snap_location, snap_blocked_message, SnapLocation};
    let text = text.trim();
    if text.is_empty() {
        return Err(tr!(
            es: "Escribe la carpeta donde guardar las grabaciones.",
            en: "Type the folder where recordings are saved.",
        )
        .into());
    }
    let mut path = PathBuf::from(text);
    if !path.is_absolute() {
        return Err(tr!(
            es: "Escribe la ruta completa de la carpeta (empieza por «/»).",
            en: "Type the full path of the folder (it starts with \"/\").",
        )
        .into());
    }
    if let Some(env) = snap {
        path = crate::snap_paths::rebase_snap_revision_path(&path, env);
    }
    // What the snap rules forbid explains the failure better than "permissions".
    let reason = |generic: &str| match snap {
        Some(env) if classify_snap_location(&path, env) == SnapLocation::Blocked => {
            snap_blocked_message().to_string()
        }
        _ => generic.to_string(),
    };
    if path.exists() && !path.is_dir() {
        return Err(tr!(
            es: "Esa ruta es un archivo, no una carpeta.",
            en: "That path is a file, not a folder.",
        )
        .into());
    }
    std::fs::create_dir_all(&path).map_err(|_| {
        reason(tr!(
            es: "No se pudo crear la carpeta. Comprueba los permisos.",
            en: "Couldn't create the folder. Check the permissions.",
        ))
    })?;
    let probe = path.join(format!(".scrivano-prueba-{}", std::process::id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|_| {
            reason(tr!(
                es: "No se puede escribir en esa carpeta. Elige otra.",
                en: "Can't write to that folder. Choose another.",
            ))
        })?;
    let _ = std::fs::remove_file(&probe);
    Ok(path)
}

#[cfg(test)]
mod provider_tests {
    use super::*;

    #[test]
    fn a_broken_server_address_is_reported_and_reset() {
        let bad = AppSettings {
            openai_host: "user@host/x".into(),
            openai_port: 0,
            ..AppSettings::default()
        };
        assert!(validate(&bad).iter().any(|i| i.field == "openai_endpoint"));
        let fixed = sanitize(bad);
        assert_eq!(fixed.openai_host, "127.0.0.1");
        assert_eq!(fixed.openai_port, 8080);
        assert!(validate(&AppSettings::default()).is_empty());
    }

    #[test]
    fn a_plain_http_remote_address_is_refused_and_cleared() {
        let bad = AppSettings {
            remote_base_url: "http://api.example.com/v1".into(),
            ..AppSettings::default()
        };
        assert!(validate(&bad).iter().any(|i| i.field == "remote_base_url"));
        assert!(sanitize(bad).remote_base_url.is_empty());
        let ok = AppSettings {
            remote_base_url: "https://api.example.com/v1".into(),
            ..AppSettings::default()
        };
        assert!(validate(&ok).is_empty());
    }

    #[test]
    fn providers_read_in_plain_spanish() {
        assert_eq!(AiProvider::Embedded.label(), "IA integrada (recomendada)");
        assert_eq!(AiProvider::ALL.len(), 6);
        let remote: Vec<AiProvider> = AiProvider::ALL
            .into_iter()
            .filter(|p| p.is_remote())
            .collect();
        assert_eq!(
            remote,
            [
                AiProvider::RemoteOpenAi,
                AiProvider::OpenRouter,
                AiProvider::ChatGpt
            ]
        );
        for p in AiProvider::ALL {
            assert!(!p.description().is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> AppSettings {
        AppSettings {
            recordings_folder: "/home/ana/Scrivano/recordings".into(),
            ..AppSettings::default()
        }
    }

    #[test]
    fn atomic_write_replaces_the_file_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        atomic_write(&path, b"a = 1\n").expect("first write");
        atomic_write(&path, b"a = 2\n").expect("second write");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "a = 2\n");
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .expect("list")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.toml".to_string()]);
    }

    #[test]
    fn atomic_write_creates_missing_folders() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a").join("b").join("settings.toml");
        atomic_write(&path, b"x").expect("write");
        assert_eq!(std::fs::read(&path).expect("read"), b"x");
    }

    #[test]
    fn a_failed_write_keeps_the_previous_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        // The target is a folder: rename onto it fails after the temp file is written.
        let target = dir.path().join("settings.toml");
        std::fs::create_dir(&target).expect("dir");
        std::fs::write(target.join("keep"), b"old").expect("seed");
        assert!(atomic_write(&target, b"new").is_err());
        assert_eq!(std::fs::read(target.join("keep")).expect("read"), b"old");
        let leftovers = std::fs::read_dir(dir.path())
            .expect("list")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0, "temp file removed");
    }

    #[test]
    fn default_settings_with_an_absolute_folder_are_valid() {
        assert_eq!(validate(&valid()), vec![]);
    }

    #[test]
    fn invalid_values_are_reported_by_field() {
        let s = AppSettings {
            ollama_port: 0,
            ollama_host: "user:pass@evil/x".into(),
            ui_scale: 3.0,
            ollama_context: 100,
            ollama_timeout_secs: 5,
            glossary: "x".repeat(GLOSSARY_MAX_CHARS + 1),
            language_default: "klingon".into(),
            recordings_folder: "relativa/carpeta".into(),
            trash_retention_days: 9_999,
            auto_artifacts: vec!["executive".into(), "poema".into()],
            ..valid()
        };
        let fields: Vec<&str> = validate(&s).iter().map(|i| i.field).collect();
        for field in [
            "ollama_port",
            "ollama_host",
            "ui_scale",
            "ollama_context",
            "ollama_timeout_secs",
            "glossary",
            "language_default",
            "recordings_folder",
            "trash_retention_days",
            "auto_artifacts",
        ] {
            assert!(fields.contains(&field), "{field} in {fields:?}");
        }
    }

    #[test]
    fn remote_hosts_are_valid_values_even_before_they_are_allowed() {
        // Whether they may be *used* is decided per request (privacy gate).
        let s = AppSettings {
            ollama_host: "192.168.1.20".into(),
            ..valid()
        };
        assert_eq!(validate(&s), vec![]);
    }

    #[test]
    fn automatic_context_and_limits_are_accepted() {
        for ctx in [0, CONTEXT_MIN, 8_192, CONTEXT_MAX] {
            let s = AppSettings {
                ollama_context: ctx,
                ..valid()
            };
            assert_eq!(validate(&s), vec![], "{ctx}");
        }
    }

    #[test]
    fn sanitize_resets_only_the_invalid_values() {
        let s = AppSettings {
            ui_scale: 0.1,
            ollama_model: "gemma2:9b".into(),
            glossary: "Laura, Postgres ".repeat(100),
            ..valid()
        };
        let fixed = sanitize(s);
        assert_eq!(fixed.ui_scale, 1.0);
        assert_eq!(fixed.ollama_model, "gemma2:9b");
        assert_eq!(fixed.glossary.chars().count(), GLOSSARY_MAX_CHARS);
        assert_eq!(validate(&fixed), vec![]);
    }

    #[test]
    fn an_unchanged_draft_is_not_dirty() {
        let base = valid();
        let draft = base.clone();
        assert!(!differs(&base, &draft));
        assert!(changed_keys(&base, &draft).is_empty());
    }

    #[test]
    fn a_changed_draft_is_dirty_and_lists_its_keys() {
        let base = valid();
        let mut draft = base.clone();
        draft.ui_scale = 1.5;
        draft.glossary = "Laura".into();
        assert!(differs(&base, &draft));
        assert_eq!(changed_keys(&base, &draft), vec!["glossary", "ui_scale"]);
    }

    #[test]
    fn merging_keeps_changes_made_elsewhere_meanwhile() {
        let base = valid();
        let mut draft = base.clone();
        draft.language_default = "en".into();
        // While the draft was open, the recorder saved another device and view.
        let mut current = base.clone();
        current.input_device_id = Some("usb-mic".into());
        current.reduce_motion = true;
        let merged = merge_draft(&current, &base, &draft);
        assert_eq!(merged.language_default, "en");
        assert_eq!(merged.input_device_id.as_deref(), Some("usb-mic"));
        assert!(merged.reduce_motion);
    }

    #[test]
    fn merging_can_clear_optional_values() {
        let mut base = valid();
        base.last_source_app = Some("Zoom".into());
        let mut draft = base.clone();
        draft.last_source_app = None;
        let merged = merge_draft(&base, &base, &draft);
        assert_eq!(merged.last_source_app, None);
    }

    #[test]
    fn language_labels_fall_back_to_the_code() {
        assert_eq!(language_label("es"), "Español");
        assert_eq!(language_label("auto"), "Detectar automáticamente");
        assert_eq!(language_label("xx"), "xx");
        for (code, label) in LANGUAGES {
            assert_eq!(language_label(code), label);
        }
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(language_label("en"), "English");
            assert_eq!(AiProvider::Embedded.label(), "Integrated AI (recommended)");
            let s = AppSettings {
                ollama_timeout_secs: 1,
                ..AppSettings::default()
            };
            assert!(validate(&s)
                .iter()
                .any(|i| i.message == "The time limit must be between 30 and 1800 seconds."));
        });
    }

    #[test]
    fn a_new_recordings_folder_must_be_absolute_and_writable() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fresh = dir.path().join("nuevas");
        assert_eq!(
            check_recordings_folder(&fresh.to_string_lossy()),
            Ok(fresh.clone())
        );
        assert!(fresh.is_dir(), "the folder is created");
        assert_eq!(
            std::fs::read_dir(&fresh).expect("list").count(),
            0,
            "the write probe is removed"
        );
        assert!(check_recordings_folder("relativa").is_err());
        assert!(check_recordings_folder("   ").is_err());
        let file = dir.path().join("archivo");
        std::fs::write(&file, b"x").expect("write");
        assert!(check_recordings_folder(&file.to_string_lossy()).is_err());
    }

    #[test]
    fn inside_a_snap_blocked_folders_explain_the_snap_rules() {
        use crate::snap_paths::{snap_blocked_message, SnapEnv};
        let dir = tempfile::tempdir().expect("temp dir");
        let home = dir.path().join("home");
        let env = SnapEnv {
            real_home: home.clone(),
            name: "scrivano".into(),
            user_data: home.join("snap/scrivano/x4"),
        };
        // A hidden folder of the home that cannot be created (its parent is a file).
        let blocker = home.join(".oculta");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::write(&blocker, b"x").expect("file");
        let hidden = blocker.join("rec");
        assert_eq!(
            check_recordings_folder_in(&hidden.to_string_lossy(), Some(&env)),
            Err(snap_blocked_message().to_string())
        );
        // Outside a snap the same failure keeps the generic reason.
        let plain = check_recordings_folder_in(&hidden.to_string_lossy(), None);
        assert!(plain.is_err());
        assert_ne!(plain, Err(snap_blocked_message().to_string()));
        // A visible home folder that fails is not blamed on the snap rules.
        let visible_blocker = home.join("archivo");
        std::fs::write(&visible_blocker, b"x").expect("file");
        let visible = visible_blocker.join("rec");
        assert_ne!(
            check_recordings_folder_in(&visible.to_string_lossy(), Some(&env)),
            Err(snap_blocked_message().to_string())
        );
    }

    #[test]
    fn inside_a_snap_an_old_revision_folder_becomes_the_current_one() {
        use crate::snap_paths::SnapEnv;
        let dir = tempfile::tempdir().expect("temp dir");
        let home = dir.path().join("home");
        let env = SnapEnv {
            real_home: home.clone(),
            name: "scrivano".into(),
            user_data: home.join("snap/scrivano/x4"),
        };
        let old = home.join("snap/scrivano/14/Scrivano/recordings");
        assert_eq!(
            check_recordings_folder_in(&old.to_string_lossy(), Some(&env)),
            Ok(env.user_data.join("Scrivano/recordings"))
        );
    }
}
