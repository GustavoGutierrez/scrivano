//! Messages between Scrivano and its embedded language model (`scrivano-llm`).
//!
//! The sidecar reads one JSON [`Request`] per line on stdin and writes one JSON
//! [`Response`] per line on stdout. There is never a network port. The first line the
//! sidecar writes is [`Response::Ready`] with its [`PROTOCOL_VERSION`]; the app refuses
//! to talk to a sidecar with another version.
//!
//! Only `serde` lives here so the app never links llama.cpp (which would clash with the
//! copy of ggml inside whisper.cpp).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bumped on every incompatible change of [`Request`] or [`Response`].
pub const PROTOCOL_VERSION: u32 = 1;

/// Name of the sidecar executable (without the platform suffix).
pub const SIDECAR_NAME: &str = "scrivano-llm";

/// Environment variable through which the app tells the sidecar to stay on the CPU
/// (the sidecar then never initialises a GPU driver).
pub const ENV_FORCE_CPU: &str = "SCRIVANO_LLM_FORCE_CPU";

/// Environment variable with the idle time, in seconds, after which the sidecar exits
/// on its own and gives all its memory back.
pub const ENV_IDLE_SECS: &str = "SCRIVANO_LLM_IDLE_SECS";

/// Executable file name of the sidecar on this platform (`scrivano-llm.exe` on Windows).
pub fn sidecar_file_name() -> String {
    format!("{SIDECAR_NAME}{}", std::env::consts::EXE_SUFFIX)
}

/// How the model may use the graphics card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuPolicy {
    /// Put as many layers on the GPU as fit in its free memory (with a margin),
    /// the rest on the CPU; CPU only when no GPU is usable.
    #[default]
    Auto,
    /// Never use the GPU.
    Cpu,
}

/// One chat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// `system`, `user` or `assistant`.
    pub role: String,
    pub content: String,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
        }
    }
}

/// Sampling settings. `temperature == 0` means greedy (deterministic) decoding.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Sampling {
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: i32,
    pub seed: u32,
}

impl Default for Sampling {
    fn default() -> Self {
        Self {
            temperature: 0.0,
            top_p: 1.0,
            top_k: 0,
            seed: 0,
        }
    }
}

/// What the app asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Loads a GGUF model (replacing the loaded one, if any).
    Load {
        model_path: String,
        /// Context window in tokens.
        n_ctx: u32,
        gpu: GpuPolicy,
    },
    /// Generates a reply to `messages`. Tokens are streamed as [`Response::Token`] and
    /// the whole text comes in [`Response::Done`].
    Generate {
        id: u64,
        messages: Vec<Message>,
        /// JSON schema the reply must follow (enforced with a grammar).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        json_schema: Option<Value>,
        #[serde(default)]
        sampling: Sampling,
        max_tokens: u32,
    },
    /// Stops generation `id` as soon as possible.
    Cancel { id: u64 },
    /// Frees the model (and its GPU memory) but keeps the process.
    Unload,
    /// Frees everything and exits.
    Shutdown,
}

/// Where the model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    /// Every layer on the graphics card.
    Gpu,
    /// Some layers on the graphics card, the rest on the processor.
    Mixed,
    Cpu,
}

/// A device the sidecar can use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// `Vulkan0`, `CPU`…
    pub name: String,
    /// Human description (`NVIDIA GeForce RTX 4070`).
    pub description: String,
    /// `Vulkan`, `CPU`, `Metal`…
    pub backend: String,
    pub memory_total: u64,
    pub memory_free: u64,
    /// A graphics device (discrete or integrated).
    pub gpu: bool,
    /// Integrated graphics sharing the system memory (never used for the model).
    #[serde(default)]
    pub integrated: bool,
}

/// The discrete graphics card the sidecar would use (the one with most free memory).
pub fn usable_gpu(devices: &[DeviceInfo]) -> Option<&DeviceInfo> {
    devices
        .iter()
        .filter(|d| d.gpu && !d.integrated)
        .max_by_key(|d| d.memory_free)
}

/// Why a generation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finish {
    /// The model said it was done.
    Stop,
    /// `max_tokens` was reached.
    Length,
    /// [`Request::Cancel`] arrived.
    Cancelled,
}

/// Timings of one generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GenerationStats {
    pub prompt_tokens: u32,
    pub prompt_ms: u64,
    pub generated_tokens: u32,
    pub generation_ms: u64,
}

impl GenerationStats {
    /// Prompt tokens read per second.
    pub fn prompt_tokens_per_second(&self) -> Option<f64> {
        rate(self.prompt_tokens, self.prompt_ms)
    }

    /// Tokens written per second.
    pub fn tokens_per_second(&self) -> Option<f64> {
        rate(self.generated_tokens, self.generation_ms)
    }
}

fn rate(tokens: u32, ms: u64) -> Option<f64> {
    (tokens > 0 && ms > 0).then(|| f64::from(tokens) * 1000.0 / ms as f64)
}

/// Kinds of failure the app can react to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The line was not a valid request.
    BadRequest,
    /// `Generate` before `Load`.
    NotLoaded,
    /// The model file is missing or not a GGUF llama.cpp can read.
    LoadFailed,
    /// The prompt does not fit in the context window.
    ContextOverflow,
    /// The JSON schema could not be turned into a grammar.
    Schema,
    /// Anything else inside llama.cpp.
    Internal,
}

/// What the sidecar answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    /// First line after start: the sidecar is ready for requests.
    Ready {
        protocol: u32,
        /// `scrivano-llm` version.
        version: String,
        devices: Vec<DeviceInfo>,
    },
    /// Model loading progress, 0.0 – 1.0.
    LoadProgress {
        fraction: f32,
    },
    Loaded {
        device: DeviceKind,
        /// Description of the GPU used, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gpu_name: Option<String>,
        gpu_layers: u32,
        total_layers: u32,
        n_ctx: u32,
        load_ms: u64,
    },
    /// A piece of generated text.
    Token {
        id: u64,
        text: String,
    },
    Done {
        id: u64,
        text: String,
        finish: Finish,
        stats: GenerationStats,
    },
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        code: ErrorCode,
        message: String,
    },
    Unloaded,
    /// Last line before exiting (after [`Request::Shutdown`] or the idle timeout).
    Bye {
        reason: String,
    },
}

/// One line of JSON (no trailing newline).
///
/// # Errors
/// Only if a value cannot be represented as JSON (never for these types).
pub fn to_line<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    serde_json::to_string(value)
}

/// Parses one line (surrounding whitespace ignored).
///
/// # Errors
/// When the line is not valid JSON for `T`.
pub fn from_line<'a, T: Deserialize<'a>>(line: &'a str) -> Result<T, serde_json::Error> {
    serde_json::from_str(line.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_are_tagged_snake_case_json_lines() {
        let load = Request::Load {
            model_path: "/m/q.gguf".into(),
            n_ctx: 8192,
            gpu: GpuPolicy::Auto,
        };
        let line = to_line(&load).expect("json");
        assert!(!line.contains('\n'));
        assert_eq!(
            serde_json::from_str::<Value>(&line).expect("value"),
            json!({"type": "load", "model_path": "/m/q.gguf", "n_ctx": 8192, "gpu": "auto"})
        );
        assert_eq!(from_line::<Request>(&line).expect("back"), load);
    }

    #[test]
    fn generate_defaults_to_greedy_sampling_without_schema() {
        let req: Request = from_line(
            r#"{"type":"generate","id":7,"messages":[{"role":"user","content":"hola"}],"max_tokens":32}"#,
        )
        .expect("parse");
        match req {
            Request::Generate {
                id,
                json_schema,
                sampling,
                max_tokens,
                messages,
            } => {
                assert_eq!(id, 7);
                assert_eq!(json_schema, None);
                assert_eq!(sampling, Sampling::default());
                assert_eq!(sampling.temperature, 0.0);
                assert_eq!(max_tokens, 32);
                assert_eq!(messages, vec![Message::user("hola")]);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn every_response_round_trips() {
        let all = vec![
            Response::Ready {
                protocol: PROTOCOL_VERSION,
                version: "2.0.0".into(),
                devices: vec![DeviceInfo {
                    name: "Vulkan0".into(),
                    description: "GPU".into(),
                    backend: "Vulkan".into(),
                    memory_total: 8,
                    memory_free: 7,
                    gpu: true,
                    integrated: false,
                }],
            },
            Response::LoadProgress { fraction: 0.5 },
            Response::Loaded {
                device: DeviceKind::Mixed,
                gpu_name: Some("GPU".into()),
                gpu_layers: 20,
                total_layers: 33,
                n_ctx: 8192,
                load_ms: 900,
            },
            Response::Token {
                id: 1,
                text: "ho".into(),
            },
            Response::Done {
                id: 1,
                text: "{}".into(),
                finish: Finish::Stop,
                stats: GenerationStats::default(),
            },
            Response::Error {
                id: None,
                code: ErrorCode::LoadFailed,
                message: "x".into(),
            },
            Response::Unloaded,
            Response::Bye {
                reason: "idle".into(),
            },
        ];
        for response in all {
            let line = to_line(&response).expect("json");
            assert_eq!(from_line::<Response>(&line).expect("back"), response);
        }
    }

    #[test]
    fn unknown_or_broken_lines_are_errors_not_panics() {
        assert!(from_line::<Request>("{\"type\":\"launch_missiles\"}").is_err());
        assert!(from_line::<Request>("not json").is_err());
        assert!(from_line::<Response>("").is_err());
    }

    #[test]
    fn speeds_need_tokens_and_time() {
        let stats = GenerationStats {
            prompt_tokens: 500,
            prompt_ms: 250,
            generated_tokens: 40,
            generation_ms: 1000,
        };
        assert_eq!(stats.prompt_tokens_per_second(), Some(2000.0));
        assert_eq!(stats.tokens_per_second(), Some(40.0));
        assert_eq!(GenerationStats::default().tokens_per_second(), None);
    }

    #[test]
    fn the_usable_gpu_is_the_discrete_one_with_most_free_memory() {
        let device = |name: &str, gpu, integrated, free| DeviceInfo {
            name: name.into(),
            description: name.into(),
            backend: "Vulkan".into(),
            memory_total: 0,
            memory_free: free,
            gpu,
            integrated,
        };
        let devices = vec![
            device("igpu", true, true, 99),
            device("small", true, false, 2),
            device("big", true, false, 6),
            device("cpu", false, false, 100),
        ];
        assert_eq!(usable_gpu(&devices).map(|d| d.name.as_str()), Some("big"));
        assert_eq!(usable_gpu(&devices[..1]), None);
        let old: DeviceInfo = from_line(
            r#"{"name":"V","description":"d","backend":"Vulkan","memory_total":1,"memory_free":1,"gpu":true}"#,
        )
        .expect("older sidecars omit the flag");
        assert!(!old.integrated);
    }

    #[test]
    fn sidecar_file_name_has_the_platform_suffix() {
        let name = sidecar_file_name();
        assert!(name.starts_with("scrivano-llm"));
        if cfg!(windows) {
            assert!(name.ends_with(".exe"));
        } else {
            assert_eq!(name, "scrivano-llm");
        }
    }
}
