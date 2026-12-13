//! Remote OpenAI-compatible providers: any server with the OpenAI chat API reached over
//! `https` with an API key, and the OpenRouter preset.
//!
//! Privacy rules (on top of those in [`super::llm`]):
//! * A non-loopback address must use `https`, and its host must have been confirmed
//!   once by the person in Ajustes → IA ("the transcript text will be sent to <host>").
//!   An unconfirmed host is refused before anything is sent.
//! * Every request with meeting text still goes through the [`ConsentGate`] first.
//! * No redirects, no proxies from the environment, time limits on every request.
//! * The key is sent only as `Authorization: Bearer …` to the configured host.
//!
//! Structured output: `response_format: json_schema` (strict) first; when the server
//! rejects it (400/422) the same approved request is repeated once with
//! `response_format: json_object` and the schema in the instructions, and the reply is
//! validated locally afterwards ([`super::validate`]) like every other reply.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};

use super::llm::{
    json_payload, private_agent, remote_status_error, ChatRequest, ConsentGate, LlmError,
    OutboundPreview, TextGenerator,
};
use super::openai_compat::content_of;

/// OpenRouter's API.
pub const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";
/// Sent to OpenRouter as `HTTP-Referer` (optional app attribution, documented).
pub const APP_URL: &str = "https://github.com/GustavoGutierrez/scrivano";
/// Sent to OpenRouter as `X-OpenRouter-Title` (optional app attribution, documented).
pub const APP_TITLE: &str = "Scrivano";

/// Time limit of listing models and testing the connection.
const LIST_TIMEOUT: Duration = Duration::from_secs(15);

/// A checked base URL (`https://host[:port]/path`, without a trailing slash).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseUrl {
    url: String,
    host: String,
    loopback: bool,
}

impl BaseUrl {
    pub fn as_str(&self) -> &str {
        &self.url
    }

    /// Host name or IP, lowercase, without brackets.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// `true` when the server is this computer.
    pub fn is_loopback(&self) -> bool {
        self.loopback
    }
}

fn invalid_address() -> LlmError {
    LlmError::Blocked(
        tr!(
            es: "La dirección del servidor remoto no es válida. Escribe la dirección base de la \
             API, por ejemplo https://api.ejemplo.com/v1.",
            en: "The remote server address is not valid. Enter the API base address, for \
             example https://api.example.com/v1."
        )
        .to_string(),
    )
}

/// Checks a base URL typed by the person. Without a scheme, `https://` is assumed.
/// `http` is accepted only for this computer; credentials, queries and fragments are
/// refused.
///
/// # Errors
/// [`LlmError::Blocked`] with the reason in plain words.
pub fn parse_base_url(text: &str) -> Result<BaseUrl, LlmError> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return Err(invalid_address());
    }
    let with_scheme = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    let url = url::Url::parse(&with_scheme).map_err(|_| invalid_address())?;
    let host = match url.host() {
        Some(url::Host::Domain(d)) => d.to_ascii_lowercase(),
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        Some(url::Host::Ipv6(ip)) => ip.to_string(),
        None => return Err(invalid_address()),
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid_address());
    }
    let loopback = super::llm::is_loopback_host(&host);
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        "http" => {
            return Err(LlmError::Blocked(
                tr!(
                    es: "Un servidor fuera de este equipo debe usar https:// para que el texto \
                     viaje cifrado.",
                    en: "A server outside this computer must use https:// so the text travels \
                     encrypted."
                )
                .to_string(),
            ))
        }
        _ => return Err(invalid_address()),
    }
    let url = url.as_str().trim_end_matches('/').to_string();
    Ok(BaseUrl {
        url,
        host,
        loopback,
    })
}

/// A remote OpenAI-compatible server and how to reach it.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct RemoteConfig {
    /// API base, for example `https://api.example.com/v1` or [`OPENROUTER_BASE_URL`].
    pub base_url: String,
    /// Sent as `Authorization: Bearer …` when not empty.
    pub api_key: String,
    /// Adds OpenRouter's optional attribution headers and routing preferences.
    pub openrouter: bool,
    /// Hosts the person confirmed in Ajustes → IA.
    pub approved_hosts: Vec<String>,
}

impl std::fmt::Debug for RemoteConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteConfig")
            .field("base_url", &self.base_url)
            .field(
                "api_key",
                &if self.api_key.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("openrouter", &self.openrouter)
            .field("approved_hosts", &self.approved_hosts)
            .finish()
    }
}

/// `true` when `host` was confirmed (or is this computer).
pub fn host_approved(base: &BaseUrl, approved: &[String]) -> bool {
    base.is_loopback() || approved.iter().any(|h| h.eq_ignore_ascii_case(base.host()))
}

/// Requests without meeting text: model list and connection test. Never sends text.
pub struct RemoteClient {
    base: BaseUrl,
    api_key: String,
    openrouter: bool,
    agent: ureq::Agent,
}

impl RemoteClient {
    /// # Errors
    /// See [`parse_base_url`].
    pub fn new(config: &RemoteConfig) -> Result<Self, LlmError> {
        Ok(Self {
            base: parse_base_url(&config.base_url)?,
            api_key: config.api_key.trim().to_string(),
            openrouter: config.openrouter,
            agent: private_agent(Duration::from_secs(600)),
        })
    }

    pub fn base(&self) -> &BaseUrl {
        &self.base
    }

    fn with_headers(&self, mut request: ureq::Request) -> ureq::Request {
        if !self.api_key.is_empty() {
            request = request.set("Authorization", &format!("Bearer {}", self.api_key));
        }
        if self.openrouter {
            request = request
                .set("HTTP-Referer", APP_URL)
                .set("X-OpenRouter-Title", APP_TITLE);
        }
        request
    }

    /// Model ids from `GET <base>/models`. For OpenRouter, only models that accept
    /// `response_format` (when the list says so).
    ///
    /// # Errors
    /// The server cannot be reached or refuses the key.
    pub fn models(&self) -> Result<Vec<String>, LlmError> {
        let request = self
            .agent
            .get(&format!("{}/models", self.base.as_str()))
            .timeout(LIST_TIMEOUT);
        match self.with_headers(request).call() {
            Ok(r) => {
                let list: Value = r.into_json().map_err(|_| LlmError::BadResponse)?;
                Ok(remote_models(&list))
            }
            Err(ureq::Error::Status(code, _)) => Err(remote_status_error(code)),
            Err(ureq::Error::Transport(_)) => Err(LlmError::RemoteUnreachable),
        }
    }
}

/// Ids of a `/models` reply, keeping only models that accept structured output when the
/// reply lists `supported_parameters` (OpenRouter).
pub fn remote_models(list: &Value) -> Vec<String> {
    let Some(data) = list.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    data.iter()
        .filter(
            |m| match m.get("supported_parameters").and_then(Value::as_array) {
                Some(params) => params
                    .iter()
                    .any(|p| matches!(p.as_str(), Some("response_format" | "structured_outputs"))),
                None => true,
            },
        )
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// Servers and models that refused `json_schema` in this session (`base|model`), so
/// later jobs go straight to JSON mode instead of sending the text twice.
fn schema_refusals() -> &'static Mutex<HashSet<String>> {
    static REFUSED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    REFUSED.get_or_init(Mutex::default)
}

/// `true` when `key` refused `json_schema` before.
pub fn schema_refused(key: &str) -> bool {
    schema_refusals().lock().is_ok_and(|set| set.contains(key))
}

/// Remembers that `key` refused `json_schema`.
pub fn mark_schema_refused(key: &str) {
    if let Ok(mut set) = schema_refusals().lock() {
        set.insert(key.to_string());
    }
}

/// How the reply is constrained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    /// `response_format: json_schema` with `strict: true`.
    JsonSchema,
    /// `response_format: json_object` and the schema in the instructions.
    JsonObject,
}

/// Body of a chat request to a remote server.
pub fn remote_body(
    request: &ChatRequest,
    model: &str,
    mode: OutputMode,
    openrouter: bool,
) -> Value {
    let (system, response_format) = match mode {
        OutputMode::JsonSchema => (
            request.system.clone(),
            json!({
                "type": "json_schema",
                "json_schema": {"name": "respuesta", "strict": true, "schema": request.schema},
            }),
        ),
        OutputMode::JsonObject => (
            format!(
                "{}\n\nReply only with a JSON object that follows this JSON schema:\n{}",
                request.system, request.schema
            ),
            json!({"type": "json_object"}),
        ),
    };
    let mut body = json!({
        "model": model,
        "stream": false,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": request.user},
        ],
        "response_format": response_format,
    });
    if mode == OutputMode::JsonSchema {
        body["temperature"] = json!(0);
        if openrouter {
            // Route only to providers that honour the schema (documented preference).
            body["provider"] = json!({"require_parameters": true});
        }
    }
    body
}

/// Chat completions on a remote server, behind the host confirmation and the
/// [`ConsentGate`].
pub struct RemoteBackend {
    client: RemoteClient,
    gate: Arc<dyn ConsentGate>,
}

impl RemoteBackend {
    /// # Errors
    /// A malformed address, or a remote host the person has not confirmed.
    pub fn new(config: &RemoteConfig, gate: Arc<dyn ConsentGate>) -> Result<Self, LlmError> {
        let client = RemoteClient::new(config)?;
        if !host_approved(client.base(), &config.approved_hosts) {
            let host = client.base().host().to_string();
            return Err(LlmError::Blocked(trf!(
                es: "Antes de enviar texto a {host} tienes que confirmarlo en Ajustes → IA.",
                en: "Before sending text to {host} you have to confirm it in Settings > AI."
            )));
        }
        Ok(Self { client, gate })
    }

    /// Same backend with another time limit per request.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.client.agent = private_agent(timeout);
        self
    }

    fn post(&self, body: Value) -> Result<String, LlmError> {
        let url = format!("{}/chat/completions", self.client.base.as_str());
        let request = self.client.with_headers(self.client.agent.post(&url));
        let response = match request.send_json(body) {
            Ok(r) if r.status() == 200 => r,
            Ok(r) => return Err(remote_status_error(r.status())),
            Err(ureq::Error::Status(code, _)) => return Err(remote_status_error(code)),
            Err(ureq::Error::Transport(_)) => return Err(LlmError::RemoteUnreachable),
        };
        let reply: Value = response.into_json().map_err(|_| LlmError::BadResponse)?;
        let content = content_of(&reply).ok_or(LlmError::BadResponse)?;
        Ok(json_payload(content).to_string())
    }
}

impl TextGenerator for RemoteBackend {
    fn chat(&self, request: &ChatRequest) -> Result<String, LlmError> {
        let model = request.model.trim();
        if model.is_empty() {
            return Err(LlmError::Blocked(
                tr!(
                    es: "Elige el modelo del proveedor remoto en Ajustes → IA.",
                    en: "Choose the remote provider's model in Settings > AI."
                )
                .to_string(),
            ));
        }
        if !self.client.base.is_loopback() {
            let preview = OutboundPreview {
                provider: self.client.base.as_str().to_string(),
                model: model.to_string(),
                text: format!("{}\n\n{}", request.system, request.user),
            };
            if !self.gate.approve(&preview) {
                return Err(LlmError::Declined);
            }
        }
        let openrouter = self.client.openrouter;
        let refusal_key = format!("{}|{model}", self.client.base.as_str());
        if !schema_refused(&refusal_key) {
            match self.post(remote_body(
                request,
                model,
                OutputMode::JsonSchema,
                openrouter,
            )) {
                Err(LlmError::Http(400 | 404 | 422)) => {
                    // The server refused the schema format without answering: the same
                    // approved text goes once more, to the same host, in plain JSON mode.
                    mark_schema_refused(&refusal_key);
                }
                other => return other,
            }
        }
        self.post(remote_body(
            request,
            model,
            OutputMode::JsonObject,
            openrouter,
        ))
    }
}

/// "Probar conexión" of a remote server: the address rules, then `GET /models`. Sends no
/// meeting text.
///
/// # Errors
/// A malformed address, an unreachable server or a refused key.
pub fn check_remote(config: &RemoteConfig) -> Result<Vec<String>, LlmError> {
    RemoteClient::new(config)?.models()
}

/// The remote server of the settings (OpenRouter's preset when it is the provider in
/// use), with its key from the credentials cache. A key is used only when it belongs to
/// the configured host.
pub fn config_for(
    s: &crate::audio_devices::AppSettings,
    credentials: &crate::credentials::Credentials,
) -> RemoteConfig {
    use crate::settings_store::AiProvider;
    let key_of = |reference: &str, expected: &str| {
        (!reference.is_empty() && reference == expected)
            .then(|| credentials.cached(reference))
            .flatten()
            .map(|k| k.expose().to_string())
            .unwrap_or_default()
    };
    if s.ai_provider() == AiProvider::OpenRouter {
        return RemoteConfig {
            base_url: OPENROUTER_BASE_URL.to_string(),
            api_key: key_of(
                &s.openrouter_key_ref,
                crate::credentials::ACCOUNT_OPENROUTER,
            ),
            openrouter: true,
            approved_hosts: s.remote_approved_hosts.clone(),
        };
    }
    let host = parse_base_url(&s.remote_base_url)
        .map(|b| b.host().to_string())
        .unwrap_or_default();
    RemoteConfig {
        base_url: s.remote_base_url.trim().to_string(),
        api_key: key_of(
            &s.remote_key_ref,
            &crate::credentials::remote_account(&host),
        ),
        openrouter: false,
        approved_hosts: s.remote_approved_hosts.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notebook::llm::DenyAll;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    struct AllowAll;

    impl ConsentGate for AllowAll {
        fn approve(&self, _preview: &OutboundPreview) -> bool {
            true
        }
    }

    fn request() -> ChatRequest {
        ChatRequest {
            model: "gpt-test".into(),
            system: "sistema".into(),
            user: "datos de la reunión".into(),
            schema: json!({"type": "object"}),
            num_ctx: None,
        }
    }

    /// Serves canned responses, one per connection, and returns what was received.
    fn server(responses: Vec<&'static str>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                let mut received = Vec::new();
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    received.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&received);
                    if text.starts_with("GET") && text.contains("\r\n\r\n") {
                        break;
                    }
                    if received.ends_with(b"}") {
                        break;
                    }
                }
                let _ = stream.write_all(response.as_bytes());
                seen.push(String::from_utf8_lossy(&received).into_owned());
            }
            seen
        });
        (port, handle)
    }

    fn local(port: u16) -> RemoteConfig {
        RemoteConfig {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            api_key: "sk-test".into(),
            openrouter: false,
            approved_hosts: Vec::new(),
        }
    }

    const OK_REPLY: &str = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
        Connection: close\r\n\r\n{\"choices\":[{\"message\":{\"content\":\"{\\\"ok\\\":1}\"}}]}";

    #[test]
    fn base_urls_need_https_outside_this_computer() {
        let url = parse_base_url("https://API.Example.com/v1/").expect("valid");
        assert_eq!(url.as_str(), "https://api.example.com/v1");
        assert_eq!(url.host(), "api.example.com");
        assert!(!url.is_loopback());
        assert_eq!(
            parse_base_url("api.example.com/v1")
                .expect("https assumed")
                .as_str(),
            "https://api.example.com/v1"
        );
        assert!(parse_base_url("http://127.0.0.1:8080/v1")
            .expect("loopback")
            .is_loopback());
        assert!(parse_base_url("http://localhost:1234/v1").is_ok());
        for bad in [
            "http://api.example.com/v1",
            "https://user:pw@api.example.com/v1",
            "https://api.example.com/v1?x=1",
            "https://api.example.com/v1#f",
            "ftp://api.example.com",
            "",
            "https://exa mple.com",
        ] {
            assert!(
                matches!(parse_base_url(bad), Err(LlmError::Blocked(_))),
                "{bad}"
            );
        }
        assert_eq!(
            parse_base_url(OPENROUTER_BASE_URL).expect("preset").host(),
            "openrouter.ai"
        );
    }

    #[test]
    fn unconfirmed_hosts_are_refused_before_sending() {
        let config = RemoteConfig {
            base_url: "https://api.example.com/v1".into(),
            ..RemoteConfig::default()
        };
        assert!(matches!(
            RemoteBackend::new(&config, Arc::new(AllowAll)),
            Err(LlmError::Blocked(_))
        ));
        let approved = RemoteConfig {
            approved_hosts: vec!["API.example.com".into()],
            ..config
        };
        let backend = RemoteBackend::new(&approved, Arc::new(DenyAll)).expect("approved");
        // Approved host, but the person says no to this request: nothing is sent.
        assert_eq!(backend.chat(&request()), Err(LlmError::Declined));
    }

    #[test]
    fn the_key_never_shows_in_debug_output() {
        let config = RemoteConfig {
            api_key: "sk-secret".into(),
            ..RemoteConfig::default()
        };
        assert!(!format!("{config:?}").contains("sk-secret"));
    }

    #[test]
    fn the_first_request_asks_for_a_strict_json_schema() {
        let (port, handle) = server(vec![OK_REPLY]);
        let backend = RemoteBackend::new(&local(port), Arc::new(DenyAll)).expect("local");
        assert_eq!(backend.chat(&request()).as_deref(), Ok("{\"ok\":1}"));
        let seen = handle.join().expect("server");
        assert!(seen[0].starts_with("POST /v1/chat/completions"));
        assert!(seen[0].contains("Bearer sk-test"));
        let body = &seen[0][seen[0].find("\r\n\r\n").expect("body") + 4..];
        let body: Value = serde_json::from_str(body).expect("json");
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(body["response_format"]["json_schema"]["strict"], true);
        assert_eq!(body["temperature"], 0);
        assert!(body.get("chat_template_kwargs").is_none());
    }

    #[test]
    fn a_rejected_schema_falls_back_to_json_object_once_and_is_remembered() {
        let (port, handle) = server(vec![
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nConnection: close\r\n\
             Content-Length: 2\r\n\r\n{}",
            OK_REPLY,
            OK_REPLY,
        ]);
        let backend = RemoteBackend::new(&local(port), Arc::new(DenyAll)).expect("local");
        assert_eq!(backend.chat(&request()).as_deref(), Ok("{\"ok\":1}"));
        assert_eq!(backend.chat(&request()).as_deref(), Ok("{\"ok\":1}"));
        let seen = handle.join().expect("server");
        assert!(seen[0].contains("json_schema"));
        assert!(seen[1].contains("\"json_object\""));
        assert!(seen[1].contains("JSON schema"));
        // The second chat goes straight to JSON mode.
        assert!(seen[2].contains("\"json_object\""));
    }

    #[test]
    fn provider_errors_become_clear_messages() {
        for (status, expected) in [
            ("401 Unauthorized", LlmError::Unauthorized),
            ("403 Forbidden", LlmError::Forbidden),
            ("429 Too Many Requests", LlmError::RateLimited),
            ("503 Service Unavailable", LlmError::RemoteServer(503)),
        ] {
            let response: &'static str = Box::leak(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Connection: close\r\nContent-Length: 2\r\n\r\n{{}}"
                )
                .into_boxed_str(),
            );
            let (port, handle) = server(vec![response]);
            let backend = RemoteBackend::new(&local(port), Arc::new(DenyAll)).expect("local");
            assert_eq!(backend.chat(&request()), Err(expected.clone()));
            let _ = handle.join();
            assert!(!expected.to_string().is_empty());
        }
        let en =
            crate::i18n::with_lang(crate::i18n::Lang::En, || LlmError::Unauthorized.to_string());
        assert!(en.contains("401"));
        assert_ne!(en, LlmError::Unauthorized.to_string());
    }

    #[test]
    fn an_unreachable_server_is_reported_as_remote() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        assert_eq!(check_remote(&local(port)), Err(LlmError::RemoteUnreachable));
    }

    #[test]
    fn models_are_listed_with_openrouter_headers_and_filtered() {
        let (port, handle) = server(vec![
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n\
             {\"data\":[{\"id\":\"a/json\",\"supported_parameters\":[\"response_format\"]},\
             {\"id\":\"b/plain\",\"supported_parameters\":[\"temperature\"]},\
             {\"id\":\"c/unknown\"}]}",
        ]);
        let config = RemoteConfig {
            openrouter: true,
            ..local(port)
        };
        assert_eq!(
            check_remote(&config),
            Ok(vec!["a/json".to_string(), "c/unknown".to_string()])
        );
        let seen = handle.join().expect("server");
        assert!(seen[0].starts_with("GET /v1/models"));
        assert!(seen[0].contains("HTTP-Referer: https://github.com/"));
        assert!(seen[0].contains("X-OpenRouter-Title: Scrivano"));
    }

    #[test]
    fn keys_follow_their_host_and_openrouter_uses_its_preset() {
        use crate::audio_devices::AppSettings;
        use crate::credentials::{remote_account, Credentials, ACCOUNT_OPENROUTER};
        use crate::settings_store::AiProvider;
        let creds = Credentials::in_memory();
        creds
            .save_now(&remote_account("a.example.com"), "sk-a")
            .expect("save");
        creds.save_now(ACCOUNT_OPENROUTER, "sk-or").expect("save");
        let mut s = AppSettings {
            ai_provider: Some(AiProvider::RemoteOpenAi),
            remote_base_url: "https://a.example.com/v1".into(),
            remote_key_ref: remote_account("a.example.com"),
            openrouter_key_ref: ACCOUNT_OPENROUTER.into(),
            ..AppSettings::default()
        };
        assert_eq!(config_for(&s, &creds).api_key, "sk-a");
        // The address changed to another host: the old key is not sent there.
        s.remote_base_url = "https://b.example.com/v1".into();
        assert_eq!(config_for(&s, &creds).api_key, "");
        s.ai_provider = Some(AiProvider::OpenRouter);
        let or = config_for(&s, &creds);
        assert_eq!(or.base_url, OPENROUTER_BASE_URL);
        assert_eq!(or.api_key, "sk-or");
        assert!(or.openrouter);
    }

    #[test]
    fn openrouter_bodies_require_providers_that_honour_the_schema() {
        let body = remote_body(&request(), "m", OutputMode::JsonSchema, true);
        assert_eq!(body["provider"]["require_parameters"], true);
        let body = remote_body(&request(), "m", OutputMode::JsonObject, true);
        assert!(body.get("provider").is_none());
        assert!(body.get("temperature").is_none());
        assert_eq!(body["messages"][1]["content"], "datos de la reunión");
    }
}
