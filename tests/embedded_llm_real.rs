//! Real runs of the embedded AI (llama.cpp sidecar). Ignored by default.
//!
//! * `notebook_extraction_bench`: runs the real notebook extraction (executive summary,
//!   tasks, decisions) of recording 1 of a copy of `SCRIVANO_BENCH_DB` with
//!   `SCRIVANO_BENCH_MODEL` (catalog id) on the GPU, or on the CPU when
//!   `SCRIVANO_BENCH_CPU=1`, and prints one JSON line of measurements.
//!   `SCRIVANO_LLM_SIDECAR` points at the `scrivano-llm` binary.
//!
//! The models come from `tests/model_download.rs` (`text_models_download`).

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use scrivano::models::ModelStore;

#[test]
#[ignore = "needs the scrivano-llm sidecar, a downloaded model and SCRIVANO_BENCH_DB"]
fn notebook_extraction_bench() {
    use scrivano::database::Database;
    use scrivano::notebook::artifacts;
    use scrivano::notebook::embedded::{EmbeddedConfig, EmbeddedLlama};
    use scrivano::notebook::jobs;
    use scrivano::notebook::llm::TextGenerator;
    use scrivano::notebook::model::ArtifactKind;
    use scrivano::notebook::worker::{self, JobEnv, WorkerConfig};

    let models = PathBuf::from(std::env::var("SCRIVANO_MODELS_DIR").expect("models dir"));
    let source = PathBuf::from(std::env::var("SCRIVANO_BENCH_DB").expect("SCRIVANO_BENCH_DB"));
    let id = std::env::var("SCRIVANO_BENCH_MODEL").unwrap_or_else(|_| "qwen3.5-4b-q4_k_m".into());
    let cpu = std::env::var("SCRIVANO_BENCH_CPU").is_ok_and(|v| v == "1");
    let sidecar = std::env::var("SCRIVANO_LLM_SIDECAR")
        .ok()
        .map(PathBuf::from);
    let model = scrivano::models::catalog::by_id(&id).expect("catalog id");
    let store = ModelStore::new(models, vec![]);
    let model_path = store.locate(model).expect("model installed");

    let tmp = tempfile::tempdir().expect("tmp");
    let db_path = tmp.path().join("recordings.db");
    std::fs::copy(&source, &db_path).expect("copy db");
    let db = Database::open(&db_path).expect("db");
    let rid: i64 = db
        .conn()
        .query_row("SELECT MIN(id) FROM recordings", [], |r| r.get(0))
        .expect("recording");

    let llm = EmbeddedLlama::new(EmbeddedConfig {
        sidecar,
        model_path,
        force_cpu: cpu,
        ..EmbeddedConfig::default()
    });
    let config = WorkerConfig {
        db_path: db_path.clone(),
        ai_model: Some(id.clone()),
        ..WorkerConfig::default()
    };
    let cancel = AtomicBool::new(false);
    let env = JobEnv {
        config: &config,
        backend: Ok(&llm as &dyn TextGenerator),
        cancel: &cancel,
        progress: &|_| {},
    };
    let mut report = serde_json::json!({"model": id, "cpu": cpu});
    for kind in [
        ArtifactKind::Executive,
        ArtifactKind::Tasks,
        ArtifactKind::Decisions,
    ] {
        let stage = worker::stage_of(kind);
        let hash = format!("bench-{}", kind.key());
        let (job_id, _) =
            jobs::enqueue(db.conn(), rid, stage, Some(kind.key()), &hash).expect("enqueue");
        let job = jobs::get(db.conn(), job_id).expect("get").expect("job");
        jobs::apply(db.conn(), job_id, jobs::JobEvent::Start).expect("start");
        let runs_before = llm.history().len();
        let start = Instant::now();
        let result = worker::run_job(&db, &job, &env);
        let secs = start.elapsed().as_secs_f64();
        let _ = jobs::apply(db.conn(), job_id, jobs::JobEvent::Succeed);
        let latest = artifacts::latest(db.conn(), rid, kind).ok().flatten();
        report[kind.key()] = serde_json::json!({
            "ok": result.is_ok(),
            "error": result.err().map(|e| format!("{e:?}")),
            "seconds": secs,
            "requests": llm.history().len() - runs_before,
            "valid": latest.as_ref().map(|a| a.valid),
            "issues": latest.as_ref().map(|a| a.issues.clone()),
            "json": latest.as_ref().map(|a| a.json.clone()),
        });
    }
    report["runs"] = serde_json::to_value(llm.history()).expect("history");
    report["loaded"] = serde_json::to_value(llm.last_load()).expect("load");
    println!("BENCH {}", report);
    drop(llm);
}

/// Builds a bench database from a recording: transcribes `SCRIVANO_PREP_WAV` (read
/// only) in Spanish with the Whisper model `SCRIVANO_PREP_WHISPER` and writes one
/// recording with its segments to `SCRIVANO_PREP_DB` (a new file).
#[test]
#[ignore = "needs a Whisper model and a WAV file"]
fn prepare_bench_db_from_wav() {
    use scrivano::database::{Database, NewRecording, NewSegment};
    use scrivano::transcription::{self, TranscriptionLanguage};

    let wav = PathBuf::from(std::env::var("SCRIVANO_PREP_WAV").expect("SCRIVANO_PREP_WAV"));
    let whisper = std::env::var("SCRIVANO_PREP_WHISPER").expect("SCRIVANO_PREP_WHISPER");
    let out = PathBuf::from(std::env::var("SCRIVANO_PREP_DB").expect("SCRIVANO_PREP_DB"));
    assert!(!out.exists(), "SCRIVANO_PREP_DB must be a new file");

    let audio = scrivano::notebook::worker::read_wav_mono_16k(&wav).expect("wav");
    let (ctx, backend) = transcription::init_whisper(&whisper, true).expect("whisper");
    let start = Instant::now();
    let (_, segments) = transcription::transcribe_with_segments(
        &ctx,
        &audio,
        TranscriptionLanguage::Spanish,
        |_| {},
    )
    .expect("transcription");
    eprintln!(
        "transcribed {:.0} s of audio in {:.1} s on {:?}: {} segments",
        audio.len() as f64 / 16_000.0,
        start.elapsed().as_secs_f64(),
        backend,
        segments.len()
    );

    let db = Database::open(&out).expect("db");
    let name = wav
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rid = db
        .insert_recording(NewRecording {
            filename: &name,
            filepath: &wav.with_extension("txt").to_string_lossy(),
            created_at: "2026-04-08 18:09:34",
            duration_secs: audio.len() as f64 / 16_000.0,
            ollama_used: false,
            ollama_model: None,
            title: None,
            tags: None,
        })
        .expect("recording");
    let rows: Vec<NewSegment<'_>> = segments
        .iter()
        .map(|s| NewSegment {
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            text: &s.text,
            track: None,
            speaker_label: None,
        })
        .collect();
    db.replace_segments(rid, &rows).expect("segments");
    for s in &segments {
        println!("[{:>7.1}] {}", s.start_sec, s.text.trim());
    }
}
