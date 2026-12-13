//! The only door to a language model (spec §7–§8 privacy).
//!
//! * [`TextGenerator`] is what the notebook needs: one structured chat call. Tests use
//!   [`ScriptedBackend`]; the app uses the embedded model
//!   ([`super::embedded::EmbeddedLlama`]), [`OllamaBackend`] or a local
//!   OpenAI-compatible server ([`super::openai_compat::OpenAiCompatibleBackend`]).
//! * Local mode accepts only a loopback host (`127.0.0.0/8`, `::1`, `localhost`) and
//!   refuses Ollama's cloud models. Hosts are never resolved through DNS to decide this.
//! * Requests never follow redirects and never use proxies from the environment.
//! * A remote provider must be enabled explicitly, and every request to it is shown to
//!   the person first (provider, model and the exact text) through a [`ConsentGate`].
//! * Nothing is resent automatically after a failure, and logs never contain text.

use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

/// One structured request: system and user messages plus the JSON schema of the reply.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub system: String,
    pub user: String,
    pub schema: Value,
    /// Context window to ask for (`options.num_ctx`).
    pub num_ctx: Option<usize>,
}

/// A failed model call. `Display` is the message shown to the person, in the active
/// interface language (`Blocked` and `Embedded` carry text already written in it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmError {
    Unreachable,
    Http(u16),
    BadResponse,
    Declined,
    Blocked(String),
    /// The embedded AI (sidecar) failed; the text explains what to do.
    Embedded(String),
    ServerUnreachable,
    /// A remote provider refused the key (401): wrong, expired or revoked.
    Unauthorized,
    /// A remote provider refused the request (403): no access to the model or region.
    Forbidden,
    /// A remote provider asked to slow down or the plan's limit was reached (429).
    RateLimited,
    /// A remote provider failed on its side (5xx).
    RemoteServer(u16),
    /// A remote provider could not be reached (network, name, certificate, time limit).
    RemoteUnreachable,
}

/// The error for an HTTP status from a remote provider.
pub fn remote_status_error(code: u16) -> LlmError {
    match code {
        401 => LlmError::Unauthorized,
        403 => LlmError::Forbidden,
        429 => LlmError::RateLimited,
        500..=599 => LlmError::RemoteServer(code),
        other => LlmError::Http(other),
    }
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::Unreachable => f.write_str(tr!(
                es: "No se pudo conectar con la IA local. Comprueba que Ollama está en marcha.",
                en: "Could not connect to the local AI. Check that Ollama is running."
            )),
            LlmError::Http(code) => f.write_str(&trf!(
                es: "La IA respondió con un error ({code}).",
                en: "The AI answered with an error ({code})."
            )),
            LlmError::BadResponse => f.write_str(tr!(
                es: "La IA devolvió una respuesta que no se pudo leer.",
                en: "The AI returned an answer that could not be read."
            )),
            LlmError::Declined => f.write_str(tr!(
                es: "Cancelaste el envío al proveedor remoto.",
                en: "You cancelled sending to the remote provider."
            )),
            LlmError::Blocked(text) | LlmError::Embedded(text) => f.write_str(text),
            LlmError::ServerUnreachable => f.write_str(tr!(
                es: "No se pudo conectar con el servidor local de IA. Comprueba que está en marcha y su \
         dirección en Ajustes → IA.",
                en: "Could not connect to the local AI server. Check that it is running and its \
                 address in Settings > AI."
            )),
            LlmError::Unauthorized => f.write_str(tr!(
                es: "El proveedor rechazó la clave (error 401). Revisa la clave o vuelve a \
                 iniciar sesión en Ajustes → IA.",
                en: "The provider rejected the key (error 401). Check the key or sign in again \
                 in Settings > AI."
            )),
            LlmError::Forbidden => f.write_str(tr!(
                es: "El proveedor no permite esta petición (error 403): tu cuenta no tiene \
                 acceso a este modelo o desde esta región.",
                en: "The provider does not allow this request (error 403): your account has no \
                 access to this model or from this region."
            )),
            LlmError::RateLimited => f.write_str(tr!(
                es: "El proveedor pide esperar o se alcanzó el límite de uso (error 429). \
                 Inténtalo más tarde.",
                en: "The provider asks you to wait or the usage limit was reached (error 429). \
                 Try again later."
            )),
            LlmError::RemoteServer(code) => f.write_str(&trf!(
                es: "El proveedor remoto tuvo un fallo en su lado (error {code}). Inténtalo \
                 más tarde.",
                en: "The remote provider failed on its side (error {code}). Try again later."
            )),
            LlmError::RemoteUnreachable => f.write_str(tr!(
                es: "No se pudo conectar con el proveedor remoto. Comprueba la conexión a \
                 internet y la dirección en Ajustes → IA.",
                en: "Could not connect to the remote provider. Check the internet connection \
                 and the address in Settings > AI."
            )),
        }
    }
}

impl std::error::Error for LlmError {}

/// A language model that answers with JSON following a schema.
pub trait TextGenerator: Send + Sync {
    /// `message.content` of the reply (not yet validated).
    fn chat(&self, request: &ChatRequest) -> Result<String, LlmError>;

    /// Context window of `model` in tokens, when the backend can tell.
    fn context_length(&self, _model: &str) -> Option<usize> {
        None
    }

    /// Frees the model's memory now if this backend holds it (the embedded AI);
    /// servers manage their own memory.
    fn release(&self) {}
}

// ── Endpoint policy ───────────────────────────────────────────────────────────

/// Where requests may go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    /// `false` for loopback hosts.
    pub remote: bool,
}

impl Endpoint {
    pub fn base_url(&self) -> String {
        if self.host.contains(':') {
            format!("http://[{}]:{}", self.host, self.port)
        } else {
            format!("http://{}:{}", self.host, self.port)
        }
    }
}

/// `true` for `localhost` and loopback IP literals. Names other than `localhost` are
/// not loopback even if DNS says so (DNS is not trusted for this decision).
pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Err(_) => false,
    }
}

/// Validates the configured host. Anything that is not a bare host name or IP literal
/// (credentials, paths, spaces) is refused; non-loopback hosts need `allow_remote`.
pub fn check_endpoint(host: &str, port: u16, allow_remote: bool) -> Result<Endpoint, LlmError> {
    let cleaned = host.trim();
    let cleaned = cleaned
        .strip_prefix("http://")
        .or_else(|| cleaned.strip_prefix("https://"))
        .unwrap_or(cleaned)
        .trim_end_matches('/');
    let cleaned = if cleaned.is_empty() {
        "localhost"
    } else {
        cleaned
    };
    let bare = cleaned.trim_start_matches('[').trim_end_matches(']');
    let well_formed = !bare.is_empty()
        && bare
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        && (bare.parse::<IpAddr>().is_ok() || !bare.contains(':'));
    if !well_formed || port == 0 {
        return Err(LlmError::Blocked(
            tr!(
                es: "La dirección de la IA no es válida. Revisa Ajustes → IA local.",
                en: "The AI address is not valid. Check Settings > Local AI."
            )
            .to_string(),
        ));
    }
    let remote = !is_loopback_host(bare);
    if remote && !allow_remote {
        return Err(LlmError::Blocked(
            tr!(
                es: "La IA está configurada en otro equipo. Por privacidad solo se usa la IA de este \
             equipo, salvo que actives «Proveedor remoto» en Ajustes → IA local.",
                en: "The AI is set up on another computer. For privacy only this computer's AI \
                 is used, unless you turn on \"Remote provider\" in Settings > Local AI."
            )
            .to_string(),
        ));
    }
    Ok(Endpoint {
        host: bare.to_string(),
        port,
        remote,
    })
}

/// Ollama names models that run in Ollama's cloud with a `cloud` tag
/// (`glm-5.1:cloud`, `gpt-oss:120b-cloud`). They send the text off this computer.
pub fn is_cloud_model(model: &str) -> bool {
    model
        .rsplit_once(':')
        .is_some_and(|(_, tag)| tag == "cloud" || tag.ends_with("-cloud"))
}

/// HTTP client for model servers: no redirects, no proxies from the environment.
pub fn private_agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .try_proxy_from_env(false)
        .timeout_connect(Duration::from_secs(5))
        .timeout(timeout)
        .build()
}

// ── Consent for remote providers ──────────────────────────────────────────────

/// What would leave the computer.
#[derive(Debug, Clone, PartialEq)]
pub struct OutboundPreview {
    pub provider: String,
    pub model: String,
    pub text: String,
}

/// Asks the person before anything is sent to a remote provider.
pub trait ConsentGate: Send + Sync {
    fn approve(&self, preview: &OutboundPreview) -> bool;
}

/// Refuses everything (no UI available).
pub struct DenyAll;

impl ConsentGate for DenyAll {
    fn approve(&self, _preview: &OutboundPreview) -> bool {
        false
    }
}

// ── Ollama ────────────────────────────────────────────────────────────────────

/// `/api/chat` with structured outputs: `format` = schema, `stream: false`,
/// temperature 0.
pub struct OllamaBackend {
    endpoint: Endpoint,
    agent: ureq::Agent,
    gate: Arc<dyn ConsentGate>,
}

impl OllamaBackend {
    pub fn new(endpoint: Endpoint, gate: Arc<dyn ConsentGate>) -> Self {
        Self {
            endpoint,
            agent: private_agent(Duration::from_secs(600)),
            gate,
        }
    }

    /// Same backend with another time limit per request (Ajustes → IA).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.agent = private_agent(timeout);
        self
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    fn check_model(&self, model: &str) -> Result<(), LlmError> {
        if !self.endpoint.remote && is_cloud_model(model) {
            return Err(LlmError::Blocked(trf!(
                es: "«{model}» funciona en la nube de Ollama y enviaría el texto fuera de tu equipo. \
                 Elige un modelo instalado en Ajustes → IA local.",
                en: "\"{model}\" runs in Ollama's cloud and would send the text off your \
                 computer. Choose an installed model in Settings > Local AI."
            )));
        }
        Ok(())
    }
}

/// Body of a structured chat request.
pub fn chat_body(request: &ChatRequest) -> Value {
    let mut options = json!({"temperature": 0});
    if let Some(ctx) = request.num_ctx {
        options["num_ctx"] = json!(ctx);
    }
    json!({
        "model": request.model,
        "stream": false,
        "think": false,
        "format": request.schema,
        "options": options,
        "messages": [
            {"role": "system", "content": request.system},
            {"role": "user", "content": request.user},
        ],
    })
}

/// The JSON object inside a reply. Some models wrap it in a Markdown fence or add a
/// sentence around it even with a schema; anything outside the outermost braces is
/// dropped (the object itself is still validated strictly afterwards).
pub fn json_payload(content: &str) -> &str {
    let trimmed = content.trim();
    match (trimmed.find('{'), trimmed.rfind('}')) {
        (Some(start), Some(end)) if start < end => &trimmed[start..=end],
        _ => trimmed,
    }
}

#[derive(Deserialize)]
struct ChatReply {
    message: ChatReplyMessage,
}

#[derive(Deserialize)]
struct ChatReplyMessage {
    content: String,
}

impl TextGenerator for OllamaBackend {
    fn chat(&self, request: &ChatRequest) -> Result<String, LlmError> {
        self.check_model(&request.model)?;
        if self.endpoint.remote {
            let preview = OutboundPreview {
                provider: self.endpoint.base_url(),
                model: request.model.clone(),
                text: format!("{}\n\n{}", request.system, request.user),
            };
            if !self.gate.approve(&preview) {
                return Err(LlmError::Declined);
            }
        }
        let url = format!("{}/api/chat", self.endpoint.base_url());
        let response = self.agent.post(&url).send_json(chat_body(request));
        let response = match response {
            Ok(r) if r.status() == 200 => r,
            Ok(r) => return Err(LlmError::Http(r.status())),
            Err(ureq::Error::Status(code, _)) => return Err(LlmError::Http(code)),
            Err(ureq::Error::Transport(_)) => return Err(LlmError::Unreachable),
        };
        let reply: ChatReply = response.into_json().map_err(|_| LlmError::BadResponse)?;
        Ok(json_payload(&reply.message.content).to_string())
    }

    fn context_length(&self, model: &str) -> Option<usize> {
        let url = format!("{}/api/show", self.endpoint.base_url());
        let value: Value = self
            .agent
            .post(&url)
            .timeout(Duration::from_secs(10))
            .send_json(json!({"model": model}))
            .ok()?
            .into_json()
            .ok()?;
        context_from_show(&value)
    }
}

/// `<architecture>.context_length` from an `/api/show` reply.
pub fn context_from_show(show: &Value) -> Option<usize> {
    show.get("model_info")?
        .as_object()?
        .iter()
        .filter(|(key, _)| key.ends_with(".context_length"))
        .filter_map(|(_, v)| v.as_u64())
        .min()
        .map(|v| v as usize)
}

// ── Installed models and advice ───────────────────────────────────────────────

/// One model installed in Ollama (`/api/tags`).
#[derive(Debug, Clone, PartialEq)]
pub struct InstalledModel {
    pub name: String,
    /// Billions of parameters, from `details.parameter_size` or the name (`7b`, `e2b`).
    pub billions: Option<f32>,
    /// Size on disk in bytes.
    pub size: Option<u64>,
}

/// Parses an `/api/tags` reply.
pub fn models_from_tags(tags: &Value) -> Vec<InstalledModel> {
    let Some(models) = tags.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<InstalledModel> = models
        .iter()
        .filter_map(|m| {
            let name = m
                .get("name")
                .or_else(|| m.get("model"))?
                .as_str()?
                .to_string();
            let declared = m
                .get("details")
                .and_then(|d| d.get("parameter_size"))
                .and_then(Value::as_str)
                .and_then(parse_billions);
            Some(InstalledModel {
                billions: declared.or_else(|| billions_from_name(&name)),
                size: m.get("size").and_then(Value::as_u64),
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `"7.6B"` → 7.6, `"494.03M"` → 0.494.
pub fn parse_billions(text: &str) -> Option<f32> {
    let t = text.trim().to_ascii_lowercase();
    let (number, scale) = if let Some(n) = t.strip_suffix('b') {
        (n, 1.0)
    } else if let Some(n) = t.strip_suffix('m') {
        (n, 0.001)
    } else {
        return None;
    };
    let value: f32 = number.trim().parse().ok()?;
    (value.is_finite() && value > 0.0).then_some(value * scale)
}

/// Size in the tag of a model name: `qwen2.5:7b` → 7, `gemma3n:e2b` → 2, `x:1.5b-q4` → 1.5.
pub fn billions_from_name(name: &str) -> Option<f32> {
    let tag = name.rsplit_once(':').map(|(_, t)| t)?;
    tag.split(['-', '_'])
        .find_map(|part| parse_billions(part.trim_start_matches('e')))
}

/// Families that "think" before answering (slow, and their reasoning is not needed).
fn is_thinking_family(name: &str) -> bool {
    let base = name.split(':').next().unwrap_or(name).to_ascii_lowercase();
    [
        "deepseek-r1",
        "qwq",
        "qwen3",
        "magistral",
        "phi4-reasoning",
        "gpt-oss",
        "cogito",
    ]
    .iter()
    .any(|family| base.starts_with(family))
}

/// Smallest size recommended for notes with evidence (smaller models invent ids and
/// mislabel proposals as decisions).
pub const RECOMMENDED_BILLIONS: f32 = 7.0;

/// How suitable a model is for meeting notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelAdvice {
    /// 7B or more and answers directly.
    Recommended,
    /// Under 7B: works, but makes more mistakes.
    Small,
    /// Reasons before answering: slower; still usable.
    Thinking,
    /// Runs in Ollama's cloud (sends text away).
    Cloud,
    /// Size unknown.
    Unknown,
}

impl ModelAdvice {
    /// One plain sentence for the model picker.
    pub fn hint(self) -> &'static str {
        match self {
            ModelAdvice::Recommended => tr!(
                es: "Recomendado: buen equilibrio entre calidad y velocidad.",
                en: "Recommended: a good balance of quality and speed."
            ),
            ModelAdvice::Small => tr!(
                es: "Modelo pequeño: es rápido, pero se equivoca más con tareas y decisiones. \
                 Mejor uno de 7B o más.",
                en: "Small model: fast, but makes more mistakes with tasks and decisions. \
                 Better one of 7B or more."
            ),
            ModelAdvice::Thinking => tr!(
                es: "Este modelo «piensa» antes de responder: tarda bastante más. Mejor uno sin \
                 razonamiento de 7B o más.",
                en: "This model \"thinks\" before answering: it takes much longer. Better a \
                 non-reasoning one of 7B or more."
            ),
            ModelAdvice::Cloud => tr!(
                es: "Funciona en la nube de Ollama: enviaría el texto fuera de tu equipo.",
                en: "Runs in Ollama's cloud: it would send the text off your computer."
            ),
            ModelAdvice::Unknown => tr!(
                es: "No se sabe su tamaño. Se recomiendan modelos de 7B o más.",
                en: "Its size is unknown. Models of 7B or more are recommended."
            ),
        }
    }
}

pub fn model_advice(model: &InstalledModel) -> ModelAdvice {
    if is_cloud_model(&model.name) {
        return ModelAdvice::Cloud;
    }
    if is_thinking_family(&model.name) {
        return ModelAdvice::Thinking;
    }
    match model.billions {
        Some(b) if b + 0.05 >= RECOMMENDED_BILLIONS => ModelAdvice::Recommended,
        Some(_) => ModelAdvice::Small,
        None => ModelAdvice::Unknown,
    }
}

/// Result of "Probar conexión".
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionCheck {
    pub version: Option<String>,
    pub models: Vec<InstalledModel>,
}

/// Checks the address (privacy rules first), then asks for the version and the models.
/// Sends no meeting text.
///
/// # Errors
/// A blocked address, an unreachable server or an unexpected reply.
pub fn test_connection(
    host: &str,
    port: u16,
    allow_remote: bool,
) -> Result<ConnectionCheck, LlmError> {
    let endpoint = check_endpoint(host, port, allow_remote)?;
    let agent = private_agent(Duration::from_secs(5));
    let get = |path: &str| -> Result<Value, LlmError> {
        match agent.get(&format!("{}{path}", endpoint.base_url())).call() {
            Ok(r) => r.into_json().map_err(|_| LlmError::BadResponse),
            Err(ureq::Error::Status(code, _)) => Err(LlmError::Http(code)),
            Err(ureq::Error::Transport(_)) => Err(LlmError::Unreachable),
        }
    };
    let tags = get("/api/tags")?;
    let version = get("/api/version")
        .ok()
        .and_then(|v| v.get("version").and_then(Value::as_str).map(str::to_string));
    Ok(ConnectionCheck {
        version,
        models: models_from_tags(&tags),
    })
}

// ── Test double ───────────────────────────────────────────────────────────────

/// Replies with scripted contents in order and records every request (offline tests).
#[derive(Default)]
pub struct ScriptedBackend {
    replies: Mutex<VecDeque<Result<String, LlmError>>>,
    requests: Mutex<Vec<ChatRequest>>,
    context: Option<usize>,
}

impl ScriptedBackend {
    pub fn new(replies: impl IntoIterator<Item = Result<String, LlmError>>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
            context: None,
        }
    }

    /// Scripted replies that all succeed.
    pub fn ok(replies: &[&str]) -> Self {
        Self::new(replies.iter().map(|r| Ok(r.to_string())))
    }

    pub fn with_context(mut self, tokens: usize) -> Self {
        self.context = Some(tokens);
        self
    }

    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().map(|r| r.clone()).unwrap_or_default()
    }
}

impl TextGenerator for ScriptedBackend {
    fn chat(&self, request: &ChatRequest) -> Result<String, LlmError> {
        if let Ok(mut log) = self.requests.lock() {
            log.push(request.clone());
        }
        self.replies
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .unwrap_or(Err(LlmError::Unreachable))
    }

    fn context_length(&self, _model: &str) -> Option<usize> {
        self.context
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_payload_drops_fences_and_chatter_only() {
        assert_eq!(json_payload("```json\n{\"a\": 1}\n```"), "{\"a\": 1}");
        assert_eq!(
            json_payload("Aquí tienes: {\"a\": {\"b\": 2}} ¡listo!"),
            "{\"a\": {\"b\": 2}}"
        );
        assert_eq!(json_payload("  {\"a\": 1} "), "{\"a\": 1}");
        assert_eq!(json_payload("sin json"), "sin json");
    }
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn loopback_hosts_are_recognised_without_dns() {
        for host in [
            "localhost",
            "LOCALHOST",
            "localhost.",
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "[::1]",
            "::ffff:127.0.0.1",
        ] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in [
            "192.168.1.20",
            "10.0.0.1",
            "0.0.0.0",
            "localhost.evil.com",
            "127.0.0.1.nip.io",
            "example.com",
            "::",
        ] {
            assert!(!is_loopback_host(host), "{host}");
        }
    }

    #[test]
    fn remote_hosts_need_the_explicit_setting() {
        assert!(
            !check_endpoint("http://localhost/", 11434, false)
                .expect("ok")
                .remote
        );
        assert!(
            check_endpoint("", 11434, false).is_ok(),
            "empty means localhost"
        );
        let blocked = check_endpoint("192.168.1.20", 11434, false).expect_err("blocked");
        assert!(matches!(blocked, LlmError::Blocked(_)));
        assert!(
            check_endpoint("192.168.1.20", 11434, true)
                .expect("allowed")
                .remote
        );
        for bad in [
            "user@localhost",
            "localhost/x",
            "local host",
            "localhost:99",
        ] {
            assert!(check_endpoint(bad, 11434, true).is_err(), "{bad}");
        }
        assert!(check_endpoint("localhost", 0, false).is_err());
        assert_eq!(
            check_endpoint("::1", 11434, false).expect("ok").base_url(),
            "http://[::1]:11434"
        );
    }

    #[test]
    fn cloud_models_are_detected_by_their_tag() {
        assert!(is_cloud_model("glm-5.1:cloud"));
        assert!(is_cloud_model("gpt-oss:120b-cloud"));
        assert!(!is_cloud_model("qwen3.5:2b"));
        assert!(!is_cloud_model("cloudy-model:7b"));
        assert!(!is_cloud_model("llama3.2"));
    }

    fn request() -> ChatRequest {
        ChatRequest {
            model: "qwen3.5:2b".into(),
            system: "sistema".into(),
            user: "datos".into(),
            schema: json!({"type": "object"}),
            num_ctx: Some(8192),
        }
    }

    #[test]
    fn body_uses_structured_outputs_without_streaming_at_temperature_zero() {
        let body = chat_body(&request());
        assert_eq!(body["stream"], false);
        assert_eq!(body["format"]["type"], "object");
        assert_eq!(body["options"]["temperature"], 0);
        assert_eq!(body["options"]["num_ctx"], 8192);
        assert_eq!(body["messages"][0]["role"], "system");
    }

    /// Serves one canned HTTP response on a loopback port and returns the request.
    fn one_shot_server(response: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(300)));
            let mut received = Vec::new();
            let mut buf = vec![0u8; 65536];
            // Headers and body may arrive in separate packets.
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                received.extend_from_slice(&buf[..n]);
                if received.ends_with(b"}") {
                    break;
                }
            }
            let _ = stream.write_all(response.as_bytes());
            String::from_utf8_lossy(&received).into_owned()
        });
        (port, handle)
    }

    #[test]
    fn redirects_are_never_followed() {
        let (port, server) = one_shot_server(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://example.com/api/chat\r\nContent-Length: 0\r\n\r\n",
        );
        let endpoint = check_endpoint("127.0.0.1", port, false).expect("loopback");
        let backend = OllamaBackend::new(endpoint, Arc::new(DenyAll));
        assert_eq!(backend.chat(&request()), Err(LlmError::Http(307)));
        let sent = server.join().expect("server");
        assert!(sent.starts_with("POST /api/chat"));
        assert!(sent.contains("\"format\""));
    }

    #[test]
    fn local_mode_refuses_cloud_models_before_sending() {
        let endpoint = check_endpoint("127.0.0.1", 9, false).expect("loopback");
        let backend = OllamaBackend::new(endpoint, Arc::new(DenyAll));
        let mut req = request();
        req.model = "glm-5.1:cloud".into();
        assert!(matches!(backend.chat(&req), Err(LlmError::Blocked(_))));
    }

    struct Recorder(Mutex<Vec<OutboundPreview>>, bool);
    impl ConsentGate for Recorder {
        fn approve(&self, preview: &OutboundPreview) -> bool {
            if let Ok(mut v) = self.0.lock() {
                v.push(preview.clone());
            }
            self.1
        }
    }

    #[test]
    fn remote_requests_show_the_exact_text_and_stop_when_declined() {
        let endpoint = check_endpoint("192.0.2.10", 11434, true).expect("remote");
        let gate = Arc::new(Recorder(Mutex::new(Vec::new()), false));
        let backend = OllamaBackend::new(endpoint, gate.clone());
        assert_eq!(backend.chat(&request()), Err(LlmError::Declined));
        let shown = gate.0.lock().expect("lock").clone();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].provider, "http://192.0.2.10:11434");
        assert_eq!(shown[0].model, "qwen3.5:2b");
        assert_eq!(shown[0].text, "sistema\n\ndatos");
    }

    #[test]
    fn context_length_is_read_from_model_info() {
        let show = json!({"model_info": {"qwen35.context_length": 262144, "general.x": 1}});
        assert_eq!(context_from_show(&show), Some(262_144));
        assert_eq!(context_from_show(&json!({})), None);
    }

    #[test]
    fn scripted_backend_records_requests_and_runs_out() {
        let backend = ScriptedBackend::ok(&["{}"]);
        assert_eq!(backend.chat(&request()).as_deref(), Ok("{}"));
        assert_eq!(backend.chat(&request()), Err(LlmError::Unreachable));
        assert_eq!(backend.requests().len(), 2);
    }

    #[test]
    fn installed_models_are_read_from_tags_with_their_size() {
        let tags = json!({"models": [
            {"name": "qwen2.5:7b", "size": 4_700_000_000u64,
             "details": {"parameter_size": "7.6B"}},
            {"name": "gemma3n:e2b", "details": {}},
            {"name": "tiny:latest", "details": {"parameter_size": "494.03M"}},
            {"nonsense": true}
        ]});
        let models = models_from_tags(&tags);
        let names: Vec<&str> = models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["gemma3n:e2b", "qwen2.5:7b", "tiny:latest"]);
        assert_eq!(models[0].billions, Some(2.0));
        assert!((models[1].billions.unwrap_or(0.0) - 7.6).abs() < 1e-4);
        assert!((models[2].billions.unwrap_or(0.0) - 0.494).abs() < 1e-3);
        assert_eq!(models[1].size, Some(4_700_000_000));
        assert!(models_from_tags(&json!({})).is_empty());
    }

    #[test]
    fn sizes_are_read_from_model_names() {
        assert_eq!(billions_from_name("llama3.1:8b"), Some(8.0));
        assert_eq!(
            billions_from_name("qwen2.5-coder:1.5b-instruct-q4_K_M"),
            Some(1.5)
        );
        assert_eq!(billions_from_name("gemma3n:e4b"), Some(4.0));
        assert_eq!(billions_from_name("mistral:latest"), None);
        assert_eq!(billions_from_name("mistral"), None);
    }

    #[test]
    fn advice_prefers_seven_b_models_that_do_not_think() {
        let m = |name: &str, b: Option<f32>| InstalledModel {
            name: name.into(),
            billions: b,
            size: None,
        };
        assert_eq!(
            model_advice(&m("qwen2.5:7b", Some(7.6))),
            ModelAdvice::Recommended
        );
        assert_eq!(
            model_advice(&m("llama3.1:8b", Some(8.0))),
            ModelAdvice::Recommended
        );
        assert_eq!(
            model_advice(&m("mistral:7b", Some(6.97))),
            ModelAdvice::Recommended
        );
        assert_eq!(model_advice(&m("gemma2:2b", Some(2.6))), ModelAdvice::Small);
        assert_eq!(
            model_advice(&m("qwen3:8b", Some(8.2))),
            ModelAdvice::Thinking
        );
        assert_eq!(
            model_advice(&m("deepseek-r1:14b", Some(14.0))),
            ModelAdvice::Thinking
        );
        assert_eq!(model_advice(&m("glm-5.1:cloud", None)), ModelAdvice::Cloud);
        assert_eq!(model_advice(&m("mystery", None)), ModelAdvice::Unknown);
    }

    #[test]
    fn connection_test_respects_the_privacy_rules_before_connecting() {
        assert!(matches!(
            test_connection("192.0.2.1", 11434, false),
            Err(LlmError::Blocked(_))
        ));
        assert!(matches!(
            test_connection("bad host/x", 11434, true),
            Err(LlmError::Blocked(_))
        ));
    }

    #[test]
    fn connection_test_reads_tags_from_a_local_server() {
        let (port, handle) = one_shot_server(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"models\":[{\"name\":\"qwen2.5:7b\",\"details\":{\"parameter_size\":\"7.6B\"}}]}",
        );
        let check = test_connection("127.0.0.1", port, false).expect("connected");
        let _ = handle.join();
        assert_eq!(check.models.len(), 1);
        assert_eq!(check.models[0].name, "qwen2.5:7b");
    }
}
