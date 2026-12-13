//! llama.cpp behind a small API: load a GGUF fitted to the free GPU memory, generate
//! with an optional JSON-schema grammar, free everything on unload.

use std::ffi::CString;
use std::num::NonZeroU32;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::data::LlamaTokenData;
use llama_cpp_2::token::data_array::LlamaTokenDataArray;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::{list_llama_ggml_backend_devices, LlamaBackendDeviceType};
use scrivano_llm_protocol::{
    DeviceInfo, DeviceKind, ErrorCode, Finish, GenerationStats, GpuPolicy, Message, Sampling,
};

use crate::policy;
use crate::template;

/// `n_gpu_layers` meaning "every layer".
const ALL_LAYERS: u32 = 999;

/// Tokens decoded per batch while reading the prompt.
const N_BATCH: u32 = 512;

/// A failure with the code the app reacts to.
#[derive(Debug)]
pub struct EngineError {
    pub code: ErrorCode,
    pub message: String,
}

impl EngineError {
    fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Result of a successful load.
#[derive(Debug, Clone)]
pub struct LoadInfo {
    pub device: DeviceKind,
    pub gpu_name: Option<String>,
    pub gpu_layers: u32,
    pub total_layers: u32,
    pub n_ctx: u32,
    pub load_ms: u64,
}

/// Result of one generation.
#[derive(Debug, Clone)]
pub struct Generated {
    pub text: String,
    pub finish: Finish,
    pub stats: GenerationStats,
}

struct Loaded {
    model: LlamaModel,
    n_ctx: u32,
    template: Option<String>,
    bos: String,
    eos: String,
}

pub struct Engine {
    backend: LlamaBackend,
    loaded: Option<Loaded>,
    threads: i32,
}

/// The devices llama.cpp can use (the CPU included).
pub fn devices() -> Vec<DeviceInfo> {
    indexed_devices().into_iter().map(|(_, d, _)| d).collect()
}

/// Devices with their llama.cpp index and whether they are a discrete card.
fn indexed_devices() -> Vec<(usize, DeviceInfo, bool)> {
    list_llama_ggml_backend_devices()
        .into_iter()
        .map(|d| (d.index, d.device_type == LlamaBackendDeviceType::Gpu, d))
        .map(|(index, discrete, d)| {
            (
                index,
                DeviceInfo {
                    gpu: matches!(
                        d.device_type,
                        LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
                    ),
                    name: d.name,
                    description: d.description,
                    backend: d.backend,
                    memory_total: d.memory_total as u64,
                    memory_free: d.memory_free as u64,
                    integrated: d.device_type == LlamaBackendDeviceType::IntegratedGpu,
                },
                discrete,
            )
        })
        .collect()
}

impl Engine {
    /// Initialises llama.cpp (and its GPU backends, unless the GPU was disabled).
    ///
    /// # Errors
    /// When llama.cpp cannot start.
    pub fn new(force_cpu: bool) -> Result<Self, EngineError> {
        #[cfg(feature = "dynamic-backends")]
        load_backend_modules(force_cpu);
        #[cfg(not(feature = "dynamic-backends"))]
        let _ = force_cpu;
        // llama.cpp's own log goes to stderr only when debugging the sidecar by hand.
        if std::env::var("SCRIVANO_LLM_DEBUG").ok().as_deref() != Some("1") {
            llama_cpp_2::send_logs_to_tracing(
                llama_cpp_2::LogOptions::default().with_logs_enabled(false),
            );
        }
        let backend = LlamaBackend::init()
            .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string()))?;
        let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
        Ok(Self {
            backend,
            loaded: None,
            threads: policy::threads(logical),
        })
    }

    fn context_params(&self, n_ctx: u32) -> LlamaContextParams {
        LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(n_ctx))
            .with_n_batch(N_BATCH)
            .with_n_ubatch(N_BATCH)
            .with_n_threads(self.threads)
            .with_n_threads_batch(self.threads)
    }

    /// Loads `path`, replacing the loaded model. With [`GpuPolicy::Auto`] llama.cpp
    /// projects the memory of every layer, the KV cache and the compute buffers and
    /// offloads as many layers as fit in the free GPU memory minus a margin.
    ///
    /// # Errors
    /// [`ErrorCode::LoadFailed`] when the file is missing or unreadable.
    pub fn load(
        &mut self,
        path: &str,
        n_ctx: u32,
        gpu: GpuPolicy,
        progress: &mut dyn FnMut(f32),
    ) -> Result<LoadInfo, EngineError> {
        self.unload();
        let start = Instant::now();
        if !std::path::Path::new(path).is_file() {
            return Err(EngineError::new(
                ErrorCode::LoadFailed,
                format!("model file not found: {path}"),
            ));
        }
        let all = indexed_devices();
        let candidates: Vec<policy::GpuCandidate> = all
            .iter()
            .filter(|(_, d, _)| d.gpu)
            .map(|(index, d, discrete)| policy::GpuCandidate {
                index: *index,
                discrete: *discrete,
                free: d.memory_free,
            })
            .collect();
        let chosen = (gpu == GpuPolicy::Auto)
            .then(|| policy::pick_gpu(&candidates))
            .flatten()
            .and_then(|index| all.iter().find(|(i, _, _)| *i == index))
            .map(|(index, d, _)| (*index, d.clone()));
        let gpu_layers = match &chosen {
            Some((index, device)) => self.fit_gpu_layers(path, n_ctx, *index, device),
            None => 0,
        };
        // Only the chosen card (never split onto integrated graphics); none for the CPU.
        let device_list: Vec<usize> = match &chosen {
            Some((index, _)) if gpu_layers > 0 => vec![*index],
            _ => Vec::new(),
        };
        let params = LlamaModelParams::default()
            .with_n_gpu_layers(gpu_layers)
            .with_devices(&device_list)
            .map_err(|e| EngineError::new(ErrorCode::LoadFailed, e.to_string()))?;
        let (tx, rx) = std::sync::mpsc::channel::<f32>();
        let params = params.with_progress_callback(move |p| {
            let _ = tx.send(p);
            true
        });
        let model = LlamaModel::load_from_file(&self.backend, path, &params)
            .map_err(|e| EngineError::new(ErrorCode::LoadFailed, e.to_string()));
        for p in rx.try_iter() {
            progress(p);
        }
        let model = model?;
        let total_layers = model.n_layer() + 1;
        let gpu_layers = gpu_layers.min(total_layers);
        let n_ctx = n_ctx.min(model.n_ctx_train()).max(512);
        let template = model
            .chat_template(None)
            .ok()
            .and_then(|t| t.to_string().ok());
        let piece = |token: LlamaToken| {
            String::from_utf8_lossy(&model.vocab().token_to_piece(token, true, None)).into_owned()
        };
        let bos = piece(model.vocab().bos());
        let eos = piece(model.vocab().eos());
        let gpu_name = chosen
            .filter(|_| gpu_layers > 0)
            .map(|(_, device)| device.description);
        self.loaded = Some(Loaded {
            model,
            n_ctx,
            template,
            bos,
            eos,
        });
        Ok(LoadInfo {
            device: policy::device_kind(gpu_layers, total_layers),
            gpu_name,
            gpu_layers,
            total_layers,
            n_ctx,
            load_ms: start.elapsed().as_millis() as u64,
        })
    }

    /// Layers to put on the GPU: llama.cpp's own projection (`common_fit_params`) with
    /// our margin; CPU only when too few layers would fit.
    fn fit_gpu_layers(&self, path: &str, n_ctx: u32, index: usize, gpu: &DeviceInfo) -> u32 {
        let Ok(c_path) = CString::new(path) else {
            return 0;
        };
        let Ok(base) = LlamaModelParams::default().with_devices(&[index]) else {
            return 0;
        };
        let mut margins: Vec<usize> = vec![0; llama_cpp_2::max_devices().max(2)];
        margins[0] = usize::try_from(policy::gpu_margin(gpu.memory_total)).unwrap_or(usize::MAX);
        let mut cparams = self.context_params(n_ctx);
        let mut params = pin!(base);
        let fitted = params.as_mut().fit_params(
            &c_path,
            &mut cparams,
            &mut margins,
            n_ctx,
            llama_cpp_sys_2::GGML_LOG_LEVEL_ERROR,
        );
        let layers = match fitted {
            // A negative count means llama.cpp left the default: everything fits.
            Ok(_) => u32::try_from(params.n_gpu_layers()).unwrap_or(ALL_LAYERS),
            Err(e) => {
                eprintln!("[scrivano-llm] no GPU fit: {e}");
                0
            }
        };
        eprintln!("[scrivano-llm] GPU fit: {layers} layers");
        // The total is not known before loading; the GGUF header has it.
        match gguf_layer_count(path).map(|n| n + 1) {
            Some(total) if layers < total && !policy::worth_offloading(layers, total) => 0,
            _ => layers,
        }
    }

    /// Frees the model (and with it every byte of GPU memory it held).
    pub fn unload(&mut self) {
        self.loaded = None;
    }

    /// Generates a reply. `on_piece` gets each piece of text; generation stops when
    /// `cancel` holds `id` or `shutdown` is set.
    ///
    /// # Errors
    /// Not loaded, prompt too long, schema not usable, or a llama.cpp failure.
    #[allow(clippy::too_many_arguments)]
    pub fn generate(
        &self,
        id: u64,
        messages: &[Message],
        json_schema: Option<&serde_json::Value>,
        sampling: Sampling,
        max_tokens: u32,
        cancel: &AtomicU64,
        shutdown: &AtomicBool,
        on_piece: &mut dyn FnMut(&str),
    ) -> Result<Generated, EngineError> {
        let loaded = self
            .loaded
            .as_ref()
            .ok_or_else(|| EngineError::new(ErrorCode::NotLoaded, "no model loaded"))?;
        let model = &loaded.model;
        let prompt = build_prompt(loaded, messages)?;
        let vocab = model.vocab();
        let add_bos =
            vocab.should_add_bos() && !loaded.bos.is_empty() && !prompt.starts_with(&loaded.bos);
        let tokens = vocab.tokenize(prompt.as_bytes(), add_bos, true);
        let n_prompt = u32::try_from(tokens.len()).unwrap_or(u32::MAX);
        if n_prompt.saturating_add(16) > loaded.n_ctx {
            return Err(EngineError::new(
                ErrorCode::ContextOverflow,
                format!(
                    "prompt of {n_prompt} tokens does not fit in {}",
                    loaded.n_ctx
                ),
            ));
        }
        let max_tokens = max_tokens.min(loaded.n_ctx - n_prompt).max(1);

        let mut grammar = match json_schema {
            Some(schema) => {
                let gbnf = llama_cpp_2::json_schema_to_grammar(&schema.to_string())
                    .map_err(|e| EngineError::new(ErrorCode::Schema, e.to_string()))?;
                Some(
                    LlamaSampler::grammar(model, &gbnf, "root")
                        .map_err(|e| EngineError::new(ErrorCode::Schema, e.to_string()))?,
                )
            }
            None => None,
        };
        let mut sampler = (sampling.temperature > 0.0).then(|| {
            let mut chain = Vec::new();
            if sampling.top_k > 0 {
                chain.push(LlamaSampler::top_k(sampling.top_k));
            }
            if sampling.top_p > 0.0 && sampling.top_p < 1.0 {
                chain.push(LlamaSampler::top_p(sampling.top_p, 1));
            }
            chain.push(LlamaSampler::temp(sampling.temperature));
            chain.push(LlamaSampler::dist(sampling.seed));
            LlamaSampler::chain_simple(chain)
        });

        let internal =
            |e: &dyn std::fmt::Display| EngineError::new(ErrorCode::Internal, e.to_string());
        let mut ctx = model
            .new_context(&self.backend, self.context_params(loaded.n_ctx))
            .map_err(|e| internal(&e))?;

        // Read the prompt.
        let prompt_start = Instant::now();
        let mut batch = LlamaBatch::new(N_BATCH as usize, 1);
        let last = tokens.len().saturating_sub(1);
        for (chunk_index, chunk) in tokens.chunks(N_BATCH as usize).enumerate() {
            batch.clear();
            for (i, token) in chunk.iter().enumerate() {
                let pos = chunk_index * N_BATCH as usize + i;
                batch
                    .add(*token, pos as i32, &[0], pos == last)
                    .map_err(|e| internal(&e))?;
            }
            ctx.decode(&mut batch).map_err(|e| internal(&e))?;
            if stop_requested(id, cancel, shutdown) {
                return Ok(Generated {
                    text: String::new(),
                    finish: Finish::Cancelled,
                    stats: GenerationStats {
                        prompt_tokens: n_prompt,
                        prompt_ms: prompt_start.elapsed().as_millis() as u64,
                        ..GenerationStats::default()
                    },
                });
            }
        }
        let prompt_ms = prompt_start.elapsed().as_millis() as u64;

        // Generate.
        let gen_start = Instant::now();
        let mut bytes: Vec<u8> = Vec::new();
        let mut emitted = 0usize;
        let mut generated = 0u32;
        let mut pos = n_prompt as i32;
        let mut logits_index = batch.n_tokens() - 1;
        let finish = loop {
            if stop_requested(id, cancel, shutdown) {
                break Finish::Cancelled;
            }
            if generated >= max_tokens {
                break Finish::Length;
            }
            let token = match sampler.as_mut() {
                Some(chain) => {
                    let mut candidates = ctx.token_data_array_ith(logits_index);
                    if let Some(g) = grammar.as_mut() {
                        candidates.apply_sampler(g);
                    }
                    candidates.apply_sampler(chain);
                    let token = candidates
                        .selected_token()
                        .unwrap_or_else(|| model.vocab().eos());
                    if let Some(g) = grammar.as_mut() {
                        let _ = g.try_accept(token);
                    }
                    token
                }
                None => greedy(&ctx, logits_index, grammar.as_mut()),
            };
            generated += 1;
            if vocab.is_eog(token) {
                break Finish::Stop;
            }
            bytes.extend_from_slice(&vocab.token_to_piece(token, false, None));
            // Emit only complete UTF-8 sequences.
            let valid = match std::str::from_utf8(&bytes[emitted..]) {
                Ok(s) => s.len(),
                Err(e) => e.valid_up_to(),
            };
            if valid > 0 {
                if let Ok(piece) = std::str::from_utf8(&bytes[emitted..emitted + valid]) {
                    on_piece(piece);
                }
                emitted += valid;
            }
            batch.clear();
            batch
                .add(token, pos, &[0], true)
                .map_err(|e| internal(&e))?;
            pos += 1;
            ctx.decode(&mut batch).map_err(|e| internal(&e))?;
            logits_index = batch.n_tokens() - 1;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let text = if json_schema.is_some() {
            text
        } else {
            template::strip_thinking(&text).to_string()
        };
        Ok(Generated {
            text,
            finish,
            stats: GenerationStats {
                prompt_tokens: n_prompt,
                prompt_ms,
                generated_tokens: generated,
                generation_ms: gen_start.elapsed().as_millis() as u64,
            },
        })
    }
}

/// With `dynamic-backends` every ggml backend is a module loaded at run time: the
/// best CPU variant for this processor (AVX2, AVX-512…) and, unless the GPU is off,
/// Vulkan. Packages put them next to the executable in `scrivano-llm-backends/cpu`
/// and `…/gpu`; development builds load them from the build directory.
#[cfg(feature = "dynamic-backends")]
fn load_backend_modules(force_cpu: bool) {
    let packaged = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("scrivano-llm-backends")))
        .filter(|dir| dir.is_dir());
    match packaged {
        Some(dir) => {
            if !force_cpu {
                llama_cpp_2::llama_backend::load_backends_from_path(&dir.join("gpu"));
            }
            llama_cpp_2::llama_backend::load_backends_from_path(&dir.join("cpu"));
        }
        None => llama_cpp_2::llama_backend::load_backends(),
    }
}

fn stop_requested(id: u64, cancel: &AtomicU64, shutdown: &AtomicBool) -> bool {
    shutdown.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst) == id
}

/// Greedy choice that checks the grammar against the best token first (one candidate
/// instead of the whole vocabulary) and only filters everything when it is refused.
fn greedy(
    ctx: &llama_cpp_2::context::LlamaContext<'_>,
    index: i32,
    grammar: Option<&mut LlamaSampler>,
) -> LlamaToken {
    let logits = ctx.get_logits_ith(index);
    let best = argmax(logits.iter().copied());
    let Some(grammar) = grammar else {
        return LlamaToken::new(best as i32);
    };
    let token = LlamaToken::new(best as i32);
    let mut one =
        LlamaTokenDataArray::new(vec![LlamaTokenData::new(token, logits[best], 0.0)], false);
    grammar.apply(&mut one);
    let chosen = if one.data.first().is_some_and(|d| d.logit().is_finite()) {
        token
    } else {
        let mut all = ctx.token_data_array_ith(index);
        grammar.apply(&mut all);
        all.data
            .iter()
            .filter(|d| d.logit().is_finite())
            .max_by(|a, b| a.logit().total_cmp(&b.logit()))
            .map_or(token, LlamaTokenData::id)
    };
    let _ = grammar.try_accept(chosen);
    chosen
}

fn argmax(values: impl Iterator<Item = f32>) -> usize {
    let mut best = 0;
    let mut best_value = f32::NEG_INFINITY;
    for (i, v) in values.enumerate() {
        if v > best_value {
            best = i;
            best_value = v;
        }
    }
    best
}

/// The prompt from the GGUF's template (MiniJinja), else llama.cpp's built-in
/// formatter; thinking is closed in both cases.
fn build_prompt(loaded: &Loaded, messages: &[Message]) -> Result<String, EngineError> {
    if let Some(source) = &loaded.template {
        match template::render(source, messages, &loaded.bos, &loaded.eos) {
            Ok(prompt) => return Ok(prompt),
            Err(e) => eprintln!("[scrivano-llm] chat template fallback: {e}"),
        }
    }
    let chat: Vec<LlamaChatMessage> = messages
        .iter()
        .filter_map(|m| LlamaChatMessage::new(m.role.clone(), m.content.clone()).ok())
        .collect();
    let template = loaded
        .model
        .chat_template(None)
        .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string()))?;
    let prompt = loaded
        .model
        .apply_chat_template(&template, &chat, true)
        .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string()))?;
    let source = loaded.template.as_deref().unwrap_or_default();
    Ok(template::close_thinking(source, prompt))
}

/// `<arch>.block_count` from the GGUF header (no tensors are read).
fn gguf_layer_count(path: &str) -> Option<u32> {
    let ctx = llama_cpp_2::gguf::GgufContext::from_file(std::path::Path::new(path))?;
    let arch_key = ctx.find_key("general.architecture");
    if arch_key < 0 {
        return None;
    }
    let arch = ctx.val_str(arch_key)?.to_string();
    let key = ctx.find_key(&format!("{arch}.block_count"));
    (key >= 0).then(|| ctx.val_u32(key))
}
