//! A local server that speaks the OpenAI chat API: the person's own `llama-server`
//! (for example on `127.0.0.1:9931`), LM Studio, vLLM…
//!
//! Same privacy rules as Ollama ([`super::llm`]): only loopback hosts unless a remote
//! provider was enabled explicitly (and then every request is shown first through the
//! [`ConsentGate`]), no redirects, no proxies from the environment. The client is
//! generic so remote providers can reuse it with `allow_remote`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::llm::{
    check_endpoint, json_payload, private_agent, ChatRequest, ConsentGate, Endpoint, LlmError,
    OutboundPreview, TextGenerator,
};

/// Where the server is and how to authenticate.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    /// Sent as `Authorization: Bearer …` when not empty.
    pub api_key: String,
    /// Non-loopback hosts are refused unless this is set.
    pub allow_remote: bool,
}

impl ServerConfig {
    /// The checked endpoint.
    ///
    /// # Errors
    /// The address is malformed, or remote while remote providers are off.
    pub fn endpoint(&self) -> Result<Endpoint, LlmError> {
        check_endpoint(&self.host, self.port, self.allow_remote)
    }
}

/// `POST /v1/chat/completions` with `response_format: json_schema`, temperature 0.
pub struct OpenAiCompatibleBackend {
    endpoint: Endpoint,
    api_key: String,
    agent: ureq::Agent,
    gate: Arc<dyn ConsentGate>,
}

impl OpenAiCompatibleBackend {
    /// # Errors
    /// See [`ServerConfig::endpoint`].
    pub fn new(config: &ServerConfig, gate: Arc<dyn ConsentGate>) -> Result<Self, LlmError> {
        Ok(Self {
            endpoint: config.endpoint()?,
            api_key: config.api_key.trim().to_string(),
            agent: private_agent(Duration::from_secs(600)),
            gate,
        })
    }

    /// Same backend with another time limit per request.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.agent = private_agent(timeout);
        self
    }

    fn get(&self, path: &str, timeout: Duration) -> Result<Value, LlmError> {
        let mut request = self
            .agent
            .get(&format!("{}{path}", self.endpoint.base_url()))
            .timeout(timeout);
        if !self.api_key.is_empty() {
            request = request.set("Authorization", &format!("Bearer {}", self.api_key));
        }
        match request.call() {
            Ok(r) => r.into_json().map_err(|_| LlmError::BadResponse),
            Err(ureq::Error::Status(code, _)) => Err(LlmError::Http(code)),
            Err(ureq::Error::Transport(_)) => Err(LlmError::ServerUnreachable),
        }
    }

    /// Model ids from `/v1/models`.
    ///
    /// # Errors
    /// The server cannot be reached or answers with something else.
    pub fn models(&self) -> Result<Vec<String>, LlmError> {
        Ok(models_from_list(
            &self.get("/v1/models", Duration::from_secs(10))?,
        ))
    }

    /// The model to use: `wanted`, or the first one the server lists.
    fn model_for(&self, wanted: &str) -> Result<String, LlmError> {
        if !wanted.trim().is_empty() {
            return Ok(wanted.trim().to_string());
        }
        self.models()?.into_iter().next().ok_or_else(|| {
            LlmError::Blocked(
                tr!(
                    es: "El servidor local no tiene ningún modelo cargado. Carga uno en el servidor \
                 y vuelve a intentarlo.",
                    en: "The local server has no model loaded. Load one on the server and try \
                     again."
                )
                .to_string(),
            )
        })
    }
}

/// Body of a structured chat request.
pub fn completion_body(request: &ChatRequest, model: &str) -> Value {
    json!({
        "model": model,
        "stream": false,
        "temperature": 0,
        "messages": [
            {"role": "system", "content": request.system},
            {"role": "user", "content": request.user},
        ],
        "response_format": {
            "type": "json_schema",
            "json_schema": {"name": "respuesta", "strict": true, "schema": request.schema},
        },
        // llama-server passes this to the chat template (Qwen 3.x: no thinking);
        // other servers ignore it.
        "chat_template_kwargs": {"enable_thinking": false},
    })
}

/// `choices[0].message.content` of a reply.
pub fn content_of(reply: &Value) -> Option<&str> {
    reply
        .get("choices")?
        .get(0)?
        .get("message")?
        .get("content")?
        .as_str()
}

/// Ids of a `/v1/models` reply.
pub fn models_from_list(list: &Value) -> Vec<String> {
    list.get("data")
        .and_then(Value::as_array)
        .map(|data| {
            data.iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

impl TextGenerator for OpenAiCompatibleBackend {
    fn chat(&self, request: &ChatRequest) -> Result<String, LlmError> {
        let model = self.model_for(&request.model)?;
        if self.endpoint.remote {
            let preview = OutboundPreview {
                provider: self.endpoint.base_url(),
                model: model.clone(),
                text: format!("{}\n\n{}", request.system, request.user),
            };
            if !self.gate.approve(&preview) {
                return Err(LlmError::Declined);
            }
        }
        let url = format!("{}/v1/chat/completions", self.endpoint.base_url());
        let mut post = self.agent.post(&url);
        if !self.api_key.is_empty() {
            post = post.set("Authorization", &format!("Bearer {}", self.api_key));
        }
        let response = match post.send_json(completion_body(request, &model)) {
            Ok(r) if r.status() == 200 => r,
            Ok(r) => return Err(LlmError::Http(r.status())),
            Err(ureq::Error::Status(code, _)) => return Err(LlmError::Http(code)),
            Err(ureq::Error::Transport(_)) => return Err(LlmError::ServerUnreachable),
        };
        let reply: Value = response.into_json().map_err(|_| LlmError::BadResponse)?;
        let content = content_of(&reply).ok_or(LlmError::BadResponse)?;
        Ok(json_payload(content).to_string())
    }

    fn context_length(&self, _model: &str) -> Option<usize> {
        // llama-server reports its context in /props; others do not say.
        let props = self.get("/props", Duration::from_secs(5)).ok()?;
        props
            .get("default_generation_settings")
            .and_then(|s| s.get("n_ctx"))
            .and_then(Value::as_u64)
            .map(|n| n as usize)
    }
}

/// Result of "Probar conexión" for a local server.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerCheck {
    pub models: Vec<String>,
}

/// Checks the address (privacy rules first), then `/v1/models`. Sends no meeting text.
///
/// # Errors
/// A blocked address, an unreachable server or an unexpected reply.
pub fn check_server(config: &ServerConfig) -> Result<ServerCheck, LlmError> {
    let backend = OpenAiCompatibleBackend::new(config, Arc::new(super::llm::DenyAll))?;
    Ok(ServerCheck {
        models: backend.models()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notebook::llm::DenyAll;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn request() -> ChatRequest {
        ChatRequest {
            model: "qwen".into(),
            system: "sistema".into(),
            user: "datos".into(),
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

    fn config(port: u16) -> ServerConfig {
        ServerConfig {
            host: "127.0.0.1".into(),
            port,
            api_key: String::new(),
            allow_remote: false,
        }
    }

    #[test]
    fn the_body_asks_for_the_schema_at_temperature_zero_without_thinking() {
        let body = completion_body(&request(), "qwen");
        assert_eq!(body["model"], "qwen");
        assert_eq!(body["temperature"], 0);
        assert_eq!(body["stream"], false);
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(
            body["response_format"]["json_schema"]["schema"]["type"],
            "object"
        );
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(body["messages"][1]["content"], "datos");
    }

    #[test]
    fn replies_and_model_lists_are_parsed() {
        let reply = json!({"choices": [{"message": {"content": "{\"a\":1}"}}]});
        assert_eq!(content_of(&reply), Some("{\"a\":1}"));
        assert_eq!(content_of(&json!({})), None);
        let list = json!({"data": [{"id": "qwen3.5-4b"}, {"id": "gemma"}, {"x": 1}]});
        assert_eq!(models_from_list(&list), ["qwen3.5-4b", "gemma"]);
        assert!(models_from_list(&json!({})).is_empty());
    }

    #[test]
    fn remote_hosts_are_refused_unless_enabled() {
        let remote = ServerConfig {
            host: "192.0.2.5".into(),
            port: 8080,
            ..ServerConfig::default()
        };
        assert!(matches!(
            OpenAiCompatibleBackend::new(&remote, Arc::new(DenyAll)),
            Err(LlmError::Blocked(_))
        ));
        let allowed = ServerConfig {
            allow_remote: true,
            ..remote
        };
        let backend = OpenAiCompatibleBackend::new(&allowed, Arc::new(DenyAll)).expect("allowed");
        assert_eq!(backend.chat(&request()), Err(LlmError::Declined));
    }

    #[test]
    fn a_chat_goes_to_the_completions_endpoint_with_the_key() {
        let (port, handle) = server(vec![
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n\
             {\"choices\":[{\"message\":{\"content\":\"Claro: {\\\"ok\\\": true}\"}}]}",
        ]);
        let cfg = ServerConfig {
            api_key: "sk-local".into(),
            ..config(port)
        };
        let backend = OpenAiCompatibleBackend::new(&cfg, Arc::new(DenyAll)).expect("local");
        assert_eq!(backend.chat(&request()).as_deref(), Ok("{\"ok\": true}"));
        let seen = handle.join().expect("server");
        assert!(seen[0].starts_with("POST /v1/chat/completions"));
        assert!(seen[0].contains("Bearer sk-local"));
        assert!(seen[0].contains("json_schema"));
    }

    #[test]
    fn without_a_model_the_first_listed_one_is_used() {
        let (port, handle) = server(vec![
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n\
             {\"data\":[{\"id\":\"local-model\"}]}",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n\
             {\"choices\":[{\"message\":{\"content\":\"{}\"}}]}",
        ]);
        let backend =
            OpenAiCompatibleBackend::new(&config(port), Arc::new(DenyAll)).expect("local");
        let mut req = request();
        req.model = String::new();
        assert_eq!(backend.chat(&req).as_deref(), Ok("{}"));
        let seen = handle.join().expect("server");
        assert!(seen[0].starts_with("GET /v1/models"));
        assert!(seen[1].contains("\"model\":\"local-model\""));
    }

    #[test]
    fn an_unreachable_server_is_reported_as_such() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        assert_eq!(
            check_server(&config(port)),
            Err(LlmError::ServerUnreachable)
        );
    }
}
