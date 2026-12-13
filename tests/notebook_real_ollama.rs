//! Real end-to-end run of the smart notebook against a local Ollama and Whisper model.
//!
//! Ignored by default. It needs:
//! - `SCRIVANO_E2E_DIR`: a scratch folder with `mic.wav` and `system.wav` (one voice per
//!   track) and optionally `mix.wav` (copied as the recording audio). The library
//!   database is created there; nothing else is touched.
//! - `models/ggml-medium-q5_0.bin` (or `SCRIVANO_E2E_WHISPER`).
//! - Ollama on localhost with `SCRIVANO_E2E_MODEL` (default `qwen3.5:2b`).
//!
//! Run: `SCRIVANO_E2E_DIR=/path cargo test --release --test notebook_real_ollama -- \
//! --ignored --nocapture`

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use scrivano::capture::TrackKind;
use scrivano::database::{Database, NewRecording, NewSegment};
use scrivano::notebook::artifacts;
use scrivano::notebook::ask::{self, AskResult};
use scrivano::notebook::jobs::{self, JobEvent, Stage};
use scrivano::notebook::llm::{check_endpoint, DenyAll, OllamaBackend, TextGenerator};
use scrivano::notebook::model::ArtifactKind;
use scrivano::notebook::search::{self, Scope};
use scrivano::notebook::voices;
use scrivano::notebook::worker::{self, JobEnv, StageError, WorkerConfig};
use scrivano::processing::{merge_segments, TrackSegment};
use scrivano::transcription::{init_whisper, transcribe_with_segments, TranscriptionLanguage};

#[test]
#[ignore = "needs a local Ollama, a Whisper model and SCRIVANO_E2E_DIR"]
fn notebook_end_to_end_with_real_models() {
    let dir = PathBuf::from(std::env::var("SCRIVANO_E2E_DIR").expect("SCRIVANO_E2E_DIR"));
    let model = std::env::var("SCRIVANO_E2E_MODEL").unwrap_or_else(|_| "qwen3.5:2b".into());
    let whisper_path = std::env::var("SCRIVANO_E2E_WHISPER")
        .unwrap_or_else(|_| "models/ggml-medium-q5_0.bin".into());
    let db_path = dir.join("recordings.db");
    let _ = std::fs::remove_file(&db_path);
    let txt = dir.join("grabacion_e2e.txt");
    std::fs::write(&txt, "").expect("txt");
    if dir.join("mix.wav").exists() {
        std::fs::copy(dir.join("mix.wav"), dir.join("grabacion_e2e.wav")).expect("wav");
    }
    let db = Database::open(&db_path).expect("db");
    let rid = db
        .insert_recording(NewRecording {
            filename: "grabacion_e2e.txt",
            filepath: &txt.to_string_lossy(),
            created_at: "2026-10-20 10:00:00",
            duration_secs: 55.0,
            ollama_used: false,
            ollama_model: None,
            title: None,
            tags: None,
        })
        .expect("recording");
    db.set_recording_category(rid, Some("Lanzamiento 1.4"))
        .expect("category");

    // Whisper on each track.
    let (ctx, backend_kind) = init_whisper(&whisper_path, true).expect("whisper model");
    println!("whisper backend: {backend_kind:?}");
    let mut found = Vec::new();
    for (track, file) in [
        (TrackKind::Mic, "mic.wav"),
        (TrackKind::System, "system.wav"),
    ] {
        let samples = worker::read_wav_mono_16k(&dir.join(file)).expect("track");
        let start = Instant::now();
        let (_, segments) =
            transcribe_with_segments(&ctx, &samples, TranscriptionLanguage::Spanish, |_| {})
                .expect("transcribe");
        println!("whisper {file}: {:.1}s", start.elapsed().as_secs_f64());
        found.extend(segments.into_iter().map(|s| TrackSegment {
            track,
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            text: s.text,
        }));
    }
    let merged = merge_segments(found);
    let rows: Vec<NewSegment<'_>> = merged
        .iter()
        .map(|s| NewSegment {
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            text: &s.text,
            track: Some(s.track.key()),
            speaker_label: Some(s.track.speaker_label()),
        })
        .collect();
    db.replace_segments(rid, &rows).expect("segments");
    voices::rename(db.conn(), rid, voices::MIC, Some("Yo")).expect("voice");

    let endpoint = check_endpoint("localhost", 11434, false).expect("loopback");
    let backend = OllamaBackend::new(endpoint, Arc::new(DenyAll));
    let config = WorkerConfig {
        db_path: db_path.clone(),
        ai_model: Some(model.clone()),
        correction_model: Some(model.clone()),
        ..WorkerConfig::default()
    };
    let cancel = AtomicBool::new(false);
    let env = JobEnv {
        config: &config,
        backend: Ok(&backend),
        cancel: &cancel,
        progress: &|_| {},
    };

    let steps: [(Stage, Option<&str>); 7] = [
        (Stage::Correct, None),
        (Stage::Summarize, Some("title")),
        (Stage::Summarize, Some("executive")),
        (Stage::Extract, Some("tasks")),
        (Stage::Extract, Some("decisions")),
        (Stage::Summarize, Some("complete")),
        (Stage::Extract, Some("jira")),
    ];
    for (stage, kind) in steps {
        let hash = format!("e2e-{}-{}", stage.key(), kind.unwrap_or(""));
        let (id, _) = jobs::enqueue(db.conn(), rid, stage, kind, &hash).expect("enqueue");
        let job = jobs::get(db.conn(), id).expect("get").expect("job");
        jobs::apply(db.conn(), id, JobEvent::Start).expect("start");
        let start = Instant::now();
        let result = worker::run_job(&db, &job, &env);
        let secs = start.elapsed().as_secs_f64();
        match result {
            Ok(()) => {
                jobs::apply(db.conn(), id, JobEvent::Succeed).expect("done");
                println!("== {} {:?}: ok in {secs:.1}s", stage.key(), kind);
            }
            Err(StageError::Failed { message, .. }) => {
                println!(
                    "== {} {:?}: FAILED in {secs:.1}s: {message}",
                    stage.key(),
                    kind
                );
            }
            Err(StageError::Cancelled) => println!("== cancelled"),
        }
    }

    println!("\n--- transcript (Whisper → corrected) ---");
    for s in db.get_segments_by_recording(rid).expect("segments") {
        println!(
            "[{:>5.1}] {:<10} {}\n{:>19}{}",
            s.start_sec,
            s.speaker_label.as_deref().unwrap_or("-"),
            s.text.trim(),
            "-> ",
            s.corrected_text.as_deref().unwrap_or("(sin cambios)")
        );
    }
    let entry = db.get_recording(rid).expect("q").expect("row");
    println!(
        "\n--- title: {:?} ({:?}) tags: {:?}",
        entry.title, entry.title_source, entry.tags
    );
    for kind in ArtifactKind::PER_RECORDING {
        if let Some(a) = artifacts::latest(db.conn(), rid, kind).expect("artifact") {
            println!(
                "\n--- {} valid={} warnings={:?} issues={:?}\n{}",
                kind.key(),
                a.valid,
                a.warnings,
                a.issues,
                serde_json::to_string_pretty(&a.json).unwrap_or_default()
            );
        }
    }
    println!("\n--- actions");
    for t in artifacts::actions_for_recording(db.conn(), rid).expect("actions") {
        println!(
            "{} | owner={:?} | due={:?}/{:?} | {:?}",
            t.title, t.owner, t.due_text, t.due_date, t.status
        );
    }

    let titles: HashMap<i64, String> =
        HashMap::from([(rid, entry.title.clone().unwrap_or_default())]);
    let names = voices::load(db.conn(), rid).expect("voices");
    for question in [
        "¿Cuándo se publica la versión?",
        "¿Quién prepara la etiqueta?",
        "¿Cuál es el presupuesto de marketing?",
    ] {
        let context = search::retrieve_context(
            db.conn(),
            question,
            &Scope::Recording(rid),
            ask::MAX_HITS,
            ask::CONTEXT_CHARS,
        )
        .expect("context");
        let start = Instant::now();
        let result: AskResult = if context.is_empty() {
            AskResult::not_found()
        } else {
            let speaker =
                |c: &search::ContextSegment| names.of_segment(&c.segment).map(str::to_string);
            ask::ask(
                &backend as &dyn TextGenerator,
                &model,
                question,
                &context,
                &titles,
                &speaker,
                "español",
            )
            .unwrap_or_else(|e| {
                println!("ask error: {e}");
                AskResult::not_found()
            })
        };
        println!(
            "\n--- ask {question} ({} fragments, {:.1}s)\n{}",
            context.len(),
            start.elapsed().as_secs_f64(),
            result.copy_text()
        );
    }
}
