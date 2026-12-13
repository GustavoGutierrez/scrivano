//! Ollama integration for Scrivano.
//!
//! Provides:
//! - Detection of a running Ollama instance (`is_available`)
//! - Listing installed models (`list_models`)
//! - Post-processing transcripts to fix redaction and typos (`improve_transcript`)
//! - Summary generation via Ollama
//! - STT fallback via Ollama

use anyhow::{Context, Result};
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::notebook::llm::{check_endpoint, is_cloud_model, private_agent};

/// Host used when the settings leave it empty.
pub const DEFAULT_HOST: &str = "localhost";
/// Port used when the settings leave it at 0.
pub const DEFAULT_PORT: u16 = 11434;

/// Host and port every request uses, taken from the settings (`set_endpoint`).
static ENDPOINT: RwLock<Option<(String, u16)>> = RwLock::new(None);

/// The person enabled a provider outside this computer (Ajustes → IA local).
static REMOTE_ALLOWED: AtomicBool = AtomicBool::new(false);

/// Allows (or forbids) a non-loopback Ollama host.
pub fn set_remote_allowed(allowed: bool) {
    REMOTE_ALLOWED.store(allowed, Ordering::SeqCst);
}

pub fn remote_allowed() -> bool {
    REMOTE_ALLOWED.load(Ordering::SeqCst)
}

/// Cleans a user-typed host and port: trims, drops a leading `http://` / `https://` and
/// a trailing `/`, and falls back to `localhost:11434` for empty values.
pub fn normalize_endpoint(host: &str, port: u16) -> (String, u16) {
    let host = host.trim();
    let host = host
        .strip_prefix("http://")
        .or_else(|| host.strip_prefix("https://"))
        .unwrap_or(host)
        .trim_end_matches('/')
        .trim();
    let host = if host.is_empty() { DEFAULT_HOST } else { host };
    let port = if port == 0 { DEFAULT_PORT } else { port };
    (host.to_string(), port)
}

/// Makes every Ollama request use `host:port` (call it when settings load or change).
pub fn set_endpoint(host: &str, port: u16) {
    let endpoint = normalize_endpoint(host, port);
    let mut guard = ENDPOINT.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some(endpoint);
}

/// Current host and port (defaults until `set_endpoint` is called).
pub fn endpoint() -> (String, u16) {
    let guard = ENDPOINT.read().unwrap_or_else(|e| e.into_inner());
    guard
        .clone()
        .unwrap_or_else(|| (DEFAULT_HOST.to_string(), DEFAULT_PORT))
}

/// Base URL of the configured server after the privacy checks: only loopback unless a
/// remote provider was enabled. These legacy helpers never send text to a remote
/// provider (that goes through `notebook::llm`, which asks first).
fn base_url() -> Result<String> {
    let (host, port) = endpoint();
    let endpoint = check_endpoint(&host, port, false).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(endpoint.base_url())
}

// ── Types ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    models: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    name: String,
}

/// Shape returned by POST /api/chat (stream:false)
#[derive(Debug, Deserialize)]
struct ChatResponse {
    message: ChatMessage,
}

#[derive(Debug, Deserialize)]
struct ChatMessage {
    content: String,
}

/// Ollama client for managing connections and requests
pub struct OllamaClient {
    host: String,
    port: u16,
}

impl OllamaClient {
    /// Create a new Ollama client with custom host and port
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            host: host.to_string(),
            port,
        }
    }

    /// Client for the host and port configured in the settings (see [`set_endpoint`]).
    pub fn default_client() -> Self {
        let (host, port) = endpoint();
        Self::new(&host, port)
    }

    /// Base URL for metadata requests (allowed for an enabled remote provider: they
    /// carry no meeting text).
    fn base_url(&self) -> Option<String> {
        check_endpoint(&self.host, self.port, remote_allowed())
            .ok()
            .map(|e| e.base_url())
    }

    /// Base URL for requests that carry text: loopback only.
    fn local_url(&self) -> Result<String> {
        check_endpoint(&self.host, self.port, false)
            .map(|e| e.base_url())
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Check if Ollama is available
    pub fn is_available(&self) -> bool {
        let Some(base) = self.base_url() else {
            return false;
        };
        private_agent(Duration::from_secs(2))
            .get(&format!("{base}/api/tags"))
            .call()
            .map(|r| r.status() == 200)
            .unwrap_or(false)
    }

    /// Check if the client supports streaming (always true for v1)
    pub fn supports_streaming(&self) -> bool {
        // For MVP, assume streaming is supported
        // Can be refined based on model capabilities
        true
    }

    /// Generate non-streaming response
    pub fn generate_non_streaming(&self, prompt: &str, model: &str) -> Result<String> {
        if is_cloud_model(model) {
            anyhow::bail!("cloud models are not used");
        }
        let body = serde_json::json!({
            "model": model,
            "stream": false,
            "think": false,  // Disable thinking for models like qwen3.5, deepseek-r1, etc.
            "prompt": prompt,
            "options": {
                "temperature": 0.3,
                "top_p": 0.9,
                "num_predict": 2048
            }
        });

        let response = private_agent(Duration::from_secs(300))
            .post(&format!("{}/api/generate", self.local_url()?))
            .send_json(body)
            .context("Failed to connect to Ollama")?;

        #[derive(Deserialize)]
        struct GenerateResponse {
            response: String,
        }

        let gen_response: GenerateResponse = response
            .into_json()
            .context("Invalid response from Ollama")?;

        if gen_response.response.is_empty() {
            return Err(anyhow::anyhow!("Ollama returned empty response"));
        }
        Ok(gen_response.response)
    }

    /// List available models. In local mode Ollama's cloud models are left out: they
    /// would send the text outside this computer.
    pub fn list_models(&self) -> Vec<String> {
        let Some(base) = self.base_url() else {
            return Vec::new();
        };
        let resp = private_agent(Duration::from_secs(5))
            .get(&format!("{base}/api/tags"))
            .call();
        let remote = self.local_url().is_err();
        match resp {
            Ok(r) => r
                .into_json::<ModelsResponse>()
                .map(|m| {
                    m.models
                        .into_iter()
                        .map(|e| e.name)
                        .filter(|name| remote || !is_cloud_model(name))
                        .collect()
                })
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }
}

// ── Public API ────────────────────────────────────────────────────────────────

/// Returns `true` if a local Ollama instance is reachable.
pub fn is_available() -> bool {
    OllamaClient::default_client().is_available()
}

/// Returns `true` if an Ollama instance is reachable at the given host:port.
pub fn is_available_at(host: &str, port: u16) -> bool {
    OllamaClient::new(host, port).is_available()
}

/// List the names of all models installed in the local Ollama instance.
/// Returns an empty `Vec` if Ollama is not reachable.
pub fn list_models() -> Vec<String> {
    OllamaClient::default_client().list_models()
}

/// List the names of all models installed in the Ollama instance at host:port.
/// Returns an empty `Vec` if Ollama is not reachable.
pub fn list_models_at(host: &str, port: u16) -> Vec<String> {
    OllamaClient::new(host, port).list_models()
}

/// Send `raw_text` to Ollama for post-processing using the Chat API.
///
/// `progress_cb` is called with values 0–100 as the request progresses.
/// Uses a background thread to simulate progress (0→90 over ~30 s).
///
/// Uses `"think": false` so reasoning/thinking models (e.g. qwen3.5, deepseek-r1)
/// skip the internal chain-of-thought and return only the final answer directly.
///
/// `custom_prompt` is an optional additional instruction to append to the system prompt.
pub fn improve_transcript<F>(
    model: &str,
    raw_text: &str,
    progress_cb: F,
    custom_prompt: Option<&str>,
) -> Result<String>
where
    F: Fn(i32) + Send + Sync + 'static,
{
    let system_prompt = build_system_prompt(custom_prompt);
    let user_prompt = format!(
        // AI prompt (owned by the prompt texts, not the interface). i18n-ignore
        "Texto a corregir:\n---\n{}\n---\n\nTexto corregido:",
        raw_text
    );

    let body = serde_json::json!({
        "model": model,
        "stream": false,
        "think": false,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user",   "content": user_prompt   }
        ],
        "options": {
            "temperature": 0.2,
            "top_p": 0.9,
            "num_predict": 4096
        }
    });

    // Shared flag: progress thread increments 0→90 over ~30 s until HTTP returns.
    let done_flag = Arc::new(AtomicI32::new(0));
    let done_thread = Arc::clone(&done_flag);
    let progress_cb = Arc::new(progress_cb);
    let progress_thread = Arc::clone(&progress_cb);

    std::thread::spawn(move || {
        for pct in (3..=90_i32).step_by(3) {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if done_thread.load(Ordering::SeqCst) != 0 {
                break;
            }
            progress_thread(pct);
        }
    });

    if is_cloud_model(model) {
        anyhow::bail!(crate::tr!(
            es: "Los modelos en la nube no se usan.",
            en: "Cloud models are not used."
        ));
    }
    let response = private_agent(Duration::from_secs(180))
        .post(&format!("{}/api/chat", base_url()?))
        .send_json(body)
        .context(crate::tr!(
            es: "No se pudo conectar con Ollama",
            en: "Could not connect to Ollama"
        ))?;

    let chat: ChatResponse = response.into_json().context(crate::tr!(
        es: "Respuesta de Ollama inválida",
        en: "Invalid response from Ollama"
    ))?;

    done_flag.store(1, Ordering::SeqCst);
    progress_cb(100);

    let cleaned = chat.message.content.trim().to_string();

    if cleaned.is_empty() {
        return Ok(raw_text.to_string());
    }

    Ok(cleaned)
}

/// Generate text using Ollama with a simple prompt (no transcript wrapping)
/// Used for title and tag generation
pub fn generate_text<F>(model: &str, prompt: &str, progress_cb: F) -> Result<String>
where
    F: Fn(i32) + Send + Sync + 'static,
{
    let body = serde_json::json!({
        "model": model,
        "stream": false,
        "think": false,
        "messages": [
            { "role": "user", "content": prompt }
        ],
        "options": {
            "temperature": 0.3,
            "top_p": 0.9,
            "num_predict": 256
        }
    });

    // Shared flag: progress thread increments 0→90 over ~10 s until HTTP returns.
    let done_flag = Arc::new(AtomicI32::new(0));
    let done_thread = Arc::clone(&done_flag);
    let progress_cb = Arc::new(progress_cb);
    let progress_thread = Arc::clone(&progress_cb);

    std::thread::spawn(move || {
        for pct in (10..=90_i32).step_by(10) {
            std::thread::sleep(std::time::Duration::from_millis(800));
            if done_thread.load(Ordering::SeqCst) != 0 {
                break;
            }
            progress_thread(pct);
        }
    });

    if is_cloud_model(model) {
        anyhow::bail!(crate::tr!(
            es: "Los modelos en la nube no se usan.",
            en: "Cloud models are not used."
        ));
    }
    let response = private_agent(Duration::from_secs(60))
        .post(&format!("{}/api/chat", base_url()?))
        .send_json(body)
        .context(crate::tr!(
            es: "No se pudo conectar con Ollama",
            en: "Could not connect to Ollama"
        ))?;

    let chat: ChatResponse = response.into_json().context(crate::tr!(
        es: "Respuesta de Ollama inválida",
        en: "Invalid response from Ollama"
    ))?;

    done_flag.store(1, Ordering::SeqCst);
    progress_cb(100);

    let cleaned = chat.message.content.trim().to_string();

    // Clean up common prefixes/suffixes that models might add
    let cleaned = cleaned
        .trim_start_matches("Título: ") // i18n-ignore
        .trim_start_matches("título: ") // i18n-ignore
        .trim_start_matches("Tags: ")
        .trim_start_matches("tags: ")
        .trim()
        .to_string();

    if cleaned.is_empty() {
        return Err(anyhow::anyhow!("Ollama returned empty response"));
    }

    Ok(cleaned)
}

// ── Prompt ────────────────────────────────────────────────────────────────────

fn build_system_prompt(custom_prompt: Option<&str>) -> String {
    // AI prompt (not interface text). i18n-ignore
    let mut base = "Eres un corrector experto de transcripciones automáticas de audio generadas por Whisper. \
     Tu única tarea es mejorar el texto transcrito siguiendo estas reglas:\n\
     1. Corrige errores ortográficos y tipográficos obvios producto del reconocimiento de voz.\n\
     2. Restaura palabras cortadas o mal unidas (ej: \"estoy bien ven ido\" → \"estoy bienvenido\").\n\
     3. Agrega puntuación y mayúsculas donde corresponda.\n\
     4. Respeta el idioma original del texto (no traduzcas ni cambies el idioma).\n\
     5. NO agregues ni inventes información que no esté en el texto original.\n\
     6. NO agregues explicaciones, comentarios, prefijos ni notas al pie.\n\
     7. Devuelve SOLO el texto corregido, nada más.\n\
     8. Si el texto ya es correcto, devuélvelo sin cambios.".to_string();

    if let Some(custom) = custom_prompt {
        if !custom.trim().is_empty() {
            base.push_str("\n\nInstrucciones adicionales:\n"); // i18n-ignore
            base.push_str(custom);
        }
    }

    base
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_endpoint_cleans_user_input() {
        assert_eq!(
            normalize_endpoint("  http://192.168.1.20/ ", 8080),
            ("192.168.1.20".to_string(), 8080)
        );
        assert_eq!(
            normalize_endpoint("https://ollama.local", 0),
            ("ollama.local".to_string(), DEFAULT_PORT)
        );
        assert_eq!(
            normalize_endpoint("", 11434),
            (DEFAULT_HOST.to_string(), 11434)
        );
    }

    #[test]
    #[ignore = "requires running Ollama instance"]
    fn detect_ollama() {
        assert!(is_available());
    }

    #[test]
    #[ignore = "requires running Ollama instance"]
    fn list_at_least_one_model() {
        let models = list_models();
        assert!(!models.is_empty(), "expected at least one installed model");
    }

    #[test]
    #[ignore = "requires running Ollama instance with qwen3.5:4b"]
    fn improve_returns_nonempty() {
        let result = improve_transcript("qwen3.5:4b", "hola komo estas ke tal", |_| {}, None);
        assert!(result.is_ok());
        let text = result.unwrap();
        assert!(!text.is_empty());
    }
}
