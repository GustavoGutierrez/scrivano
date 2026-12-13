//! `scrivano-llm`: Scrivano's embedded language model.
//!
//! A separate process so the app never links a second copy of ggml (whisper.cpp has
//! its own), so a GPU driver crash cannot take the app down, and so all of the
//! model's memory (RAM and VRAM) is given back simply by exiting.
//!
//! It speaks the JSON-lines protocol of `scrivano-llm-protocol` on stdin/stdout and
//! never opens a network port. It exits on `shutdown`, when stdin closes (the app
//! went away) or after an idle time without requests.
//!
//! `scrivano-llm --probe` prints the devices as one JSON line and exits.

mod engine;
mod policy;
mod template;

use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;

use scrivano_llm_protocol::{
    from_line, to_line, ErrorCode, Request, Response, ENV_FORCE_CPU, ENV_IDLE_SECS,
    PROTOCOL_VERSION,
};

use crate::engine::Engine;

/// No generation has this id: nothing is cancelled.
const NO_CANCEL: u64 = u64::MAX;

fn send(response: &Response) {
    let Ok(line) = to_line(response) else {
        return;
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// What the stdin thread hands to the main loop.
enum Incoming {
    Request(Request),
    Invalid(String),
    Closed,
}

fn main() {
    let force_cpu = policy::force_cpu(std::env::var(ENV_FORCE_CPU).ok().as_deref());
    if force_cpu {
        // Read by ggml when its Vulkan backend registers: the GPU driver is never
        // touched. Set before any thread exists.
        std::env::set_var("GGML_DISABLE_VULKAN", "1");
    }
    let idle = policy::idle_from(std::env::var(ENV_IDLE_SECS).ok().as_deref());

    let mut engine = match Engine::new(force_cpu) {
        Ok(engine) => engine,
        Err(e) => {
            send(&Response::Error {
                id: None,
                code: e.code,
                message: e.message,
            });
            std::process::exit(2);
        }
    };
    let devices = engine::devices();
    if std::env::args().any(|a| a == "--probe") {
        send(&Response::Ready {
            protocol: PROTOCOL_VERSION,
            version: env!("CARGO_PKG_VERSION").to_string(),
            devices,
        });
        return;
    }

    // stdin is read on its own thread so `cancel` and `shutdown` arrive while a
    // generation is running.
    let cancel = Arc::new(AtomicU64::new(NO_CANCEL));
    let shutdown = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<Incoming>();
    {
        let cancel = cancel.clone();
        let shutdown = shutdown.clone();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let incoming = match from_line::<Request>(&line) {
                    Ok(Request::Cancel { id }) => {
                        cancel.store(id, Ordering::SeqCst);
                        continue;
                    }
                    Ok(request) => {
                        if request == Request::Shutdown {
                            shutdown.store(true, Ordering::SeqCst);
                        }
                        Incoming::Request(request)
                    }
                    Err(e) => Incoming::Invalid(e.to_string()),
                };
                if tx.send(incoming).is_err() {
                    return;
                }
            }
            shutdown.store(true, Ordering::SeqCst);
            let _ = tx.send(Incoming::Closed);
        });
    }

    send(&Response::Ready {
        protocol: PROTOCOL_VERSION,
        version: env!("CARGO_PKG_VERSION").to_string(),
        devices,
    });

    let reason = loop {
        let incoming = match rx.recv_timeout(idle) {
            Ok(incoming) => incoming,
            Err(RecvTimeoutError::Timeout) => break "idle",
            Err(RecvTimeoutError::Disconnected) => break "closed",
        };
        let request = match incoming {
            Incoming::Request(request) => request,
            Incoming::Invalid(message) => {
                send(&Response::Error {
                    id: None,
                    code: ErrorCode::BadRequest,
                    message,
                });
                continue;
            }
            Incoming::Closed => break "closed",
        };
        match request {
            Request::Load {
                model_path,
                n_ctx,
                gpu,
            } => {
                let mut last = -1.0f32;
                let result = engine.load(&model_path, n_ctx, gpu, &mut |fraction| {
                    if fraction - last >= 0.1 || fraction >= 1.0 {
                        last = fraction;
                        send(&Response::LoadProgress { fraction });
                    }
                });
                match result {
                    Ok(info) => send(&Response::Loaded {
                        device: info.device,
                        gpu_name: info.gpu_name,
                        gpu_layers: info.gpu_layers,
                        total_layers: info.total_layers,
                        n_ctx: info.n_ctx,
                        load_ms: info.load_ms,
                    }),
                    Err(e) => send(&Response::Error {
                        id: None,
                        code: e.code,
                        message: e.message,
                    }),
                }
            }
            Request::Generate {
                id,
                messages,
                json_schema,
                sampling,
                max_tokens,
            } => {
                let result = engine.generate(
                    id,
                    &messages,
                    json_schema.as_ref(),
                    sampling,
                    max_tokens,
                    &cancel,
                    &shutdown,
                    &mut |text| {
                        send(&Response::Token {
                            id,
                            text: text.to_string(),
                        })
                    },
                );
                let _ = cancel.compare_exchange(id, NO_CANCEL, Ordering::SeqCst, Ordering::SeqCst);
                match result {
                    Ok(done) => send(&Response::Done {
                        id,
                        text: done.text,
                        finish: done.finish,
                        stats: done.stats,
                    }),
                    Err(e) => send(&Response::Error {
                        id: Some(id),
                        code: e.code,
                        message: e.message,
                    }),
                }
            }
            Request::Cancel { .. } => {}
            Request::Unload => {
                engine.unload();
                send(&Response::Unloaded);
            }
            Request::Shutdown => break "shutdown",
        }
        if shutdown.load(Ordering::SeqCst) {
            break "shutdown";
        }
    };
    engine.unload();
    send(&Response::Bye {
        reason: reason.to_string(),
    });
    drop(engine);
    // The stdin thread may still be blocked reading: exit the whole process.
    std::process::exit(0);
}
