//! What happens after "Finalizar" (spec §2.5): the audio is saved first, always; text and
//! AI come afterwards, in the background, with per-stage progress, cancel and retry.
//!
//! 1. [`save_session`]: closes the capture, writes the listening mix
//!    `grabacion_<ts>.wav`, registers the recording, its parts, events and markers.
//!    From here on the meeting is playable even if nothing else works.
//! 2. [`process_recording`]: transcribes each track on its own (48 → 16 kHz with an
//!    anti-alias filter), stores segments with their voice label, merges them
//!    chronologically into the `.txt`, then optionally improves the text and adds a
//!    title with Ollama.
//!
//! [`recover_session`] runs step 1 for a session interrupted by a crash.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use whisper_rs::WhisperContext;

use crate::capture::assemble::{read_track_16k, write_mix, PartRef, TrackSource};
use crate::capture::engine::{lock, ConsumerOutput, EngineOutput};
use crate::capture::manifest::{mark_finished, SessionManifest};
use crate::capture::recovery::{gaps, repair_session, scan_session};
use crate::capture::{samples_to_secs, CaptureEvent, EventKind, TrackKind, SAMPLE_RATE};
use crate::database::{Database, NewRecording, RecordingEventRow};
use crate::transcription::{transcribe_with_segments_cancellable, TranscriptionLanguage};

/// Tracks whose loudest sample stays below this are not sent to Whisper (it would only
/// invent text out of silence).
pub const SILENT_TRACK_PEAK: f32 = 0.003;

/// Returns at most the first `max_chars` characters of `text`, never splitting a multibyte
/// character (byte slicing like `&text[..n]` panics on accented Spanish text).
pub fn char_prefix(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((byte_index, _)) => &text[..byte_index],
        None => text,
    }
}

/// Stage of the background job, shown with its own progress.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    SavingAudio,
    Transcribing {
        track: TrackKind,
        /// 1-based index among the tracks being transcribed, and their count.
        step: usize,
        steps: usize,
    },
    Improving,
    Titling,
    Done,
    /// Text could not be created; the audio is safe. Retry is possible.
    Failed(String),
    Cancelled,
}

impl Stage {
    pub fn is_running(&self) -> bool {
        !matches!(self, Stage::Done | Stage::Failed(_) | Stage::Cancelled)
    }
}

/// Shared state of the job (UI reads it with short locks).
#[derive(Debug, Clone)]
pub struct JobState {
    pub stage: Stage,
    pub recording_id: Option<i64>,
    /// Set once the audio is saved; the UI shows "Audio guardado" and clears it.
    pub audio_saved_notice: bool,
    /// The audio could not be saved (shown as a persistent error).
    pub save_error: Option<String>,
    /// The saved recording (for "Reintentar").
    pub saved: Option<SavedRecording>,
}

impl Default for JobState {
    fn default() -> Self {
        Self {
            stage: Stage::SavingAudio,
            recording_id: None,
            audio_saved_notice: false,
            save_error: None,
            saved: None,
        }
    }
}

/// Handle shared between the UI and the job thread.
#[derive(Clone, Default)]
pub struct Job {
    pub state: Arc<Mutex<JobState>>,
    pub cancel: Arc<AtomicBool>,
    /// Progress of the current stage, 0–100 (-1 = unknown).
    pub progress: Arc<AtomicI32>,
}

impl Job {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> JobState {
        lock(&self.state).clone()
    }

    pub fn set_stage(&self, stage: Stage) {
        self.progress.store(0, Ordering::SeqCst);
        lock(&self.state).stage = stage;
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// Everything the processing step needs from the settings.
#[derive(Clone)]
pub struct ProcessingConfig {
    pub db_path: PathBuf,
    pub whisper: Option<Arc<WhisperContext>>,
    pub language: String,
    /// Ollama model to improve the text and title the meeting (`None` = no AI).
    pub ollama_model: Option<String>,
}

/// What the user typed in "Nueva grabación".
#[derive(Debug, Clone, Default)]
pub struct SaveDetails {
    pub session_id: String,
    pub session_dir: PathBuf,
    pub recordings_folder: PathBuf,
    pub title: Option<String>,
    pub source_app: Option<String>,
    pub created_at: String,
}

/// A recording whose audio is on disk and registered.
#[derive(Debug, Clone)]
pub struct SavedRecording {
    pub recording_id: i64,
    pub txt_path: PathBuf,
    pub wav_path: PathBuf,
    pub tracks: Vec<TrackSource>,
    pub duration_secs: f64,
}

fn unix_ts() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Paths of a new recording that do not overwrite an existing one.
fn recording_paths(folder: &Path) -> (String, PathBuf, PathBuf) {
    let mut ts = unix_ts();
    loop {
        let filename = format!("grabacion_{ts}.txt");
        let txt = folder.join(&filename);
        let wav = folder.join(format!("grabacion_{ts}.wav"));
        if !txt.exists() && !wav.exists() {
            return (filename, txt, wav);
        }
        ts += 1;
    }
}

fn event_row(session_id: &str, recording_id: i64, event: &CaptureEvent) -> RecordingEventRow {
    RecordingEventRow {
        id: 0,
        session_id: session_id.to_string(),
        recording_id: Some(recording_id),
        position_samples: event.position as i64,
        sample_rate: i64::from(SAMPLE_RATE),
        wall_time: event.wall_time.clone(),
        kind: event.kind.key().to_string(),
        track: event.track.map(|t| t.key().to_string()),
        note: event.note.clone(),
    }
}

/// Writes the mix and registers the recording (shared by finish and recovery).
fn register_recording(
    details: &SaveDetails,
    tracks: Vec<TrackSource>,
    duration_samples: u64,
    events: &[CaptureEvent],
    db_path: &Path,
) -> Result<SavedRecording> {
    std::fs::create_dir_all(&details.recordings_folder)
        .context("No se pudo crear la carpeta de grabaciones")?;
    let (filename, txt_path, wav_path) = recording_paths(&details.recordings_folder);
    write_mix(&tracks, &wav_path).context("No se pudo guardar el audio mezclado")?;
    // The transcript file exists from the start: the library and exports rely on it.
    std::fs::write(&txt_path, "").context("No se pudo crear el archivo de texto")?;

    let db = Database::open(&db_path.to_path_buf()).context("No se pudo abrir la biblioteca")?;
    let duration_secs = samples_to_secs(duration_samples);
    let txt = txt_path.to_string_lossy().into_owned();
    let recording_id = db.insert_recording(NewRecording {
        filename: &filename,
        filepath: &txt,
        created_at: &details.created_at,
        duration_secs,
        ollama_used: false,
        ollama_model: None,
        title: details.title.as_deref().filter(|t| !t.trim().is_empty()),
        tags: None,
    })?;
    db.update_recording_capture_info(
        recording_id,
        details.source_app.as_deref(),
        SAMPLE_RATE as i32,
        1,
    )?;
    // Parts may not all be registered (crash, recovery): register them all now.
    for track in &tracks {
        for part in &track.parts {
            db.upsert_track_part(&crate::database::TrackPartRow {
                session_id: details.session_id.clone(),
                track: track.track.key().to_string(),
                part_index: (part.start_sample / crate::capture::PART_SAMPLES) as i64,
                path: part.path.to_string_lossy().into_owned(),
                start_sample: part.start_sample as i64,
                length: part.length as i64,
                sample_rate: i64::from(SAMPLE_RATE),
                status: part_status(&part.path).to_string(),
                hash: None,
                recording_id: Some(recording_id),
            })?;
        }
    }
    db.insert_recording_session(&details.session_id, &details.session_dir.to_string_lossy())?;
    db.link_session_to_recording(&details.session_id, recording_id)?;
    for event in events {
        db.insert_recording_event(&event_row(&details.session_id, recording_id, event))?;
        if event.kind == EventKind::Marker {
            db.insert_highlight(
                recording_id,
                samples_to_secs(event.position),
                event.note.as_deref(),
            )?;
        }
    }
    mark_finished(&details.session_dir, Some(recording_id))
        .context("No se pudo marcar la sesión como guardada")?;
    Ok(SavedRecording {
        recording_id,
        txt_path,
        wav_path,
        tracks,
        duration_secs,
    })
}

/// `recovered` for copies repaired after a crash, `complete` otherwise.
fn part_status(path: &Path) -> &'static str {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name.ends_with(".recovered.wav") {
        "recovered"
    } else {
        "complete"
    }
}

/// Step 1 after "Finalizar": turns the engine output into a saved recording.
pub fn save_session(
    output: EngineOutput,
    details: &SaveDetails,
    db_path: &Path,
) -> Result<SavedRecording> {
    let mut tracks = Vec::new();
    let mut errors = Vec::new();
    for (track, result) in output.tracks {
        match result {
            Ok(ConsumerOutput::Disk(files)) => {
                let parts: Vec<PartRef> = files
                    .parts
                    .into_iter()
                    .map(|p| PartRef {
                        path: p.path,
                        start_sample: p.start_sample,
                        length: p.length,
                    })
                    .collect();
                if !parts.is_empty() {
                    tracks.push(TrackSource { track, parts });
                }
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("{}: {e}", track.speaker_label())),
        }
    }
    if tracks.is_empty() {
        anyhow::bail!(if errors.is_empty() {
            "No llegó audio de ninguna fuente, así que no hay nada que guardar.".to_string()
        } else {
            format!("No se pudo guardar el audio ({}).", errors.join("; "))
        });
    }
    let end = tracks
        .iter()
        .map(TrackSource::end_sample)
        .max()
        .unwrap_or(0);
    let duration = output.useful_samples.max(end);
    register_recording(details, tracks, duration, &output.events, db_path)
}

/// Step 1 for an interrupted session: repairs copies of open parts, marks the gaps and
/// registers the recording. Original files are never modified.
pub fn recover_session(
    session_dir: &Path,
    recordings_folder: &Path,
    db_path: &Path,
) -> Result<SavedRecording> {
    let scan = scan_session(session_dir).context("No se pudo leer la grabación interrumpida")?;
    if !scan.has_audio() {
        anyhow::bail!("La grabación interrumpida no tiene audio que se pueda recuperar.");
    }
    let repaired = repair_session(&scan).context("No se pudo reparar una parte del audio")?;
    let total = scan.length_samples();
    let mut events = Vec::new();
    let mut tracks = Vec::new();
    for (track, parts) in repaired {
        for (start, end) in gaps(&parts, total) {
            events.push(CaptureEvent {
                position: start,
                wall_time: crate::library_index::local_now_string(),
                kind: EventKind::Gap,
                track: Some(track),
                note: Some(format!(
                    "Sin audio recuperable durante {:.1} s",
                    samples_to_secs(end - start)
                )),
            });
        }
        let parts: Vec<PartRef> = parts
            .into_iter()
            .map(|p| PartRef {
                path: p.path,
                start_sample: p.start_sample,
                length: p.length,
            })
            .collect();
        if !parts.is_empty() {
            tracks.push(TrackSource { track, parts });
        }
    }
    let manifest: &SessionManifest = &scan.manifest;
    let details = SaveDetails {
        session_id: manifest.session_id.clone(),
        session_dir: session_dir.to_path_buf(),
        recordings_folder: recordings_folder.to_path_buf(),
        title: Some(
            manifest
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Grabación recuperada".to_string()),
        ),
        source_app: manifest.source_app.clone(),
        created_at: manifest.started_at.clone(),
    };
    register_recording(&details, tracks, total, &events, db_path)
}

/// Rebuilds the track list of a recording from the database (retry after a failure).
pub fn tracks_of_recording(db: &Database, recording_id: i64) -> Result<Vec<TrackSource>> {
    let mut tracks: Vec<TrackSource> = Vec::new();
    for row in db.list_track_parts_for_recording(recording_id)? {
        let Some(kind) = TrackKind::from_key(&row.track) else {
            continue;
        };
        let part = PartRef {
            path: PathBuf::from(&row.path),
            start_sample: row.start_sample.max(0) as u64,
            length: row.length.max(0) as u64,
        };
        match tracks.iter_mut().find(|t| t.track == kind) {
            Some(track) => track.parts.push(part),
            None => tracks.push(TrackSource {
                track: kind,
                parts: vec![part],
            }),
        }
    }
    tracks.sort_by_key(|t| t.track);
    Ok(tracks)
}

/// One transcribed segment with its track.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackSegment {
    pub track: TrackKind,
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
}

/// Both tracks' segments in chronological order (ties: microphone first).
pub fn merge_segments(mut segments: Vec<TrackSegment>) -> Vec<TrackSegment> {
    segments.sort_by(|a, b| {
        a.start_sec
            .total_cmp(&b.start_sec)
            .then(a.track.cmp(&b.track))
    });
    segments
}

/// `mm:ss` or `h:mm:ss`.
fn stamp(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Transcript text: one line per segment with its time and voice.
pub fn transcript_text(segments: &[TrackSegment]) -> String {
    segments
        .iter()
        .map(|s| {
            format!(
                "[{}] {}: {}",
                stamp(s.start_sec),
                s.track.speaker_label(),
                s.text.trim()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Step 2: text and AI for a saved recording. Updates `job`; never touches the audio.
pub fn process_recording(
    recording_id: i64,
    tracks: &[TrackSource],
    txt_path: &Path,
    config: &ProcessingConfig,
    job: &Job,
) {
    match run_processing(recording_id, tracks, txt_path, config, job) {
        Ok(()) => job.set_stage(Stage::Done),
        Err(_) if job.cancelled() => job.set_stage(Stage::Cancelled),
        Err(e) => {
            eprintln!("[processing] {e:#}");
            job.set_stage(Stage::Failed(format!("{e}")));
        }
    }
}

fn run_processing(
    recording_id: i64,
    tracks: &[TrackSource],
    txt_path: &Path,
    config: &ProcessingConfig,
    job: &Job,
) -> Result<()> {
    let Some(ctx) = config.whisper.clone() else {
        anyhow::bail!(
            "Falta el modelo que convierte la voz en texto. El audio está guardado: añade el \
             modelo en «Estado y ayuda» y pulsa Reintentar."
        );
    };
    let language = TranscriptionLanguage::from_code(&config.language)
        .unwrap_or(TranscriptionLanguage::Spanish);
    let mut segments = Vec::new();
    let steps = tracks.len();
    for (i, track) in tracks.iter().enumerate() {
        job.set_stage(Stage::Transcribing {
            track: track.track,
            step: i + 1,
            steps,
        });
        let input = read_track_16k(track, &job.cancel)
            .with_context(|| format!("No se pudo leer la pista {}", track.track.speaker_label()))?;
        if job.cancelled() {
            anyhow::bail!("cancelado");
        }
        if input.peak < SILENT_TRACK_PEAK || input.samples.is_empty() {
            eprintln!(
                "[processing] pista {} en silencio: no se transcribe",
                track.track.key()
            );
            continue;
        }
        let progress = job.progress.clone();
        let (_, found) = transcribe_with_segments_cancellable(
            &ctx,
            &input.samples,
            language,
            move |pct| progress.store(pct, Ordering::SeqCst),
            Some(job.cancel.clone()),
        )
        .with_context(|| {
            format!(
                "No se pudo transcribir la pista {}",
                track.track.speaker_label()
            )
        })?;
        segments.extend(found.into_iter().map(|s| TrackSegment {
            track: track.track,
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            text: s.text,
        }));
    }
    let merged = merge_segments(segments);
    let raw_text = transcript_text(&merged);

    let db = Database::open(&config.db_path.clone()).context("No se pudo abrir la biblioteca")?;
    db.delete_segments(recording_id)?;
    for s in &merged {
        db.insert_track_segment(
            recording_id,
            s.start_sec,
            s.end_sec,
            &s.text,
            s.track.key(),
            s.track.speaker_label(),
        )?;
    }
    std::fs::write(txt_path, &raw_text).context("No se pudo guardar el texto")?;
    db.mark_recording_has_transcript(recording_id)?;

    let Some(model) = config.ollama_model.clone().filter(|m| !m.is_empty()) else {
        return Ok(());
    };
    if raw_text.trim().is_empty() || job.cancelled() {
        return Ok(());
    }
    job.set_stage(Stage::Improving);
    let plain: Vec<crate::transcription::TranscriptSegment> = merged
        .iter()
        .map(|s| crate::transcription::TranscriptSegment {
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            text: format!("{}: {}", s.track.speaker_label(), s.text),
        })
        .collect();
    let progress = job.progress.clone();
    let improved = crate::ollama_block::improve_transcript_blocks(
        &model,
        &raw_text,
        &plain,
        5,
        move |block, total, pct| {
            let overall = if total > 0 {
                (block as i32 * 100 + pct) / total as i32
            } else {
                100
            };
            progress.store(overall.clamp(0, 100), Ordering::SeqCst);
        },
        None,
    )
    .unwrap_or_else(|e| {
        eprintln!("[processing] mejora con IA: {e}");
        raw_text.clone()
    });
    if job.cancelled() {
        anyhow::bail!("cancelado");
    }
    std::fs::write(txt_path, &improved).context("No se pudo guardar el texto mejorado")?;

    job.set_stage(Stage::Titling);
    let title_prompt = format!(
        "Genera un título corto (máximo 6 palabras) que resuma la siguiente reunión. Solo \
         responde con el título, sin comillas, sin explicaciones:\n\n{}",
        char_prefix(&improved, 1500)
    );
    let title = crate::ollama::generate_text(&model, &title_prompt, |_| {})
        .ok()
        .map(|t| t.trim().replace('"', "").replace('\n', " "))
        .filter(|t| !t.is_empty());
    let tags_prompt = format!(
        "Genera exactamente 5 palabras clave (tags) separadas por comas para esta reunión. \
         Solo las 5 palabras separadas por comas, sin explicaciones:\n\n{}",
        char_prefix(&improved, 1500)
    );
    let tags = crate::ollama::generate_text(&model, &tags_prompt, |_| {})
        .ok()
        .map(|t| t.trim().replace('"', "").replace('\n', ", "))
        .filter(|t| !t.is_empty());
    let current_title = db
        .list_recordings()?
        .into_iter()
        .find(|r| r.id == recording_id)
        .and_then(|r| r.title);
    // A title typed by the user wins over the generated one.
    let title = current_title.or(title);
    db.update_recording_title_and_tags(recording_id, title.as_deref(), tags.as_deref())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::engine::EngineOutput;
    use crate::capture::manifest::{ManifestTrack, SessionManifest};
    use crate::capture::parts::{PartWriter, TrackFiles};
    use crate::capture::CaptureMode;

    fn seg(track: TrackKind, start: f64, text: &str) -> TrackSegment {
        TrackSegment {
            track,
            start_sec: start,
            end_sec: start + 1.0,
            text: text.to_string(),
        }
    }

    #[test]
    fn segments_merge_chronologically_with_voice_labels() {
        let merged = merge_segments(vec![
            seg(TrackKind::System, 4.0, "Perfecto."),
            seg(TrackKind::Mic, 1.0, "Buen día."),
            seg(TrackKind::System, 1.0, "Hola."),
        ]);
        let order: Vec<&str> = merged.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(order, vec!["Buen día.", "Hola.", "Perfecto."]);
        assert_eq!(
            transcript_text(&merged),
            "[00:01] Micrófono: Buen día.\n[00:01] Sistema: Hola.\n[00:04] Sistema: Perfecto."
        );
        assert_eq!(stamp(3_725.0), "1:02:05");
    }

    #[test]
    fn char_prefix_never_splits_multibyte_characters() {
        let text = "ñandú ó";
        assert_eq!(char_prefix(text, 2), "ña");
        assert_eq!(char_prefix(text, 5), "ñandú");
        assert_eq!(char_prefix(text, 100), text);
        assert_eq!(char_prefix("", 3), "");
        // 1 500 accented characters are 3 000 bytes: byte slicing at 1 500 would panic.
        let long = "ó".repeat(2_000);
        assert_eq!(char_prefix(&long, 1_500).chars().count(), 1_500);
    }

    fn write_track(dir: &Path, track: TrackKind, value: f32, len: usize) -> TrackFiles {
        let mut w = PartWriter::new(
            dir,
            track,
            crate::capture::assemble::session_format(),
            crate::capture::PART_SAMPLES,
        );
        w.write_at(0, &vec![value; len]).expect("write");
        w.finish().expect("finish")
    }

    fn details(root: &Path, session_dir: &Path) -> SaveDetails {
        SaveDetails {
            session_id: "s-save".into(),
            session_dir: session_dir.to_path_buf(),
            recordings_folder: root.to_path_buf(),
            title: Some("Planificación".into()),
            source_app: Some("Google Meet".into()),
            created_at: "2026-12-12 10:00:00".into(),
        }
    }

    #[test]
    fn saving_writes_the_mix_and_registers_everything_before_any_text() {
        let root = tempfile::tempdir().expect("tempdir");
        let session_dir = root.path().join("sessions").join("s-save");
        std::fs::create_dir_all(&session_dir).expect("dir");
        let mic = write_track(&session_dir, TrackKind::Mic, 0.2, 48_000);
        let system = write_track(&session_dir, TrackKind::System, 0.4, 24_000);
        let output = EngineOutput {
            tracks: vec![
                (TrackKind::Mic, Ok(ConsumerOutput::Disk(mic))),
                (TrackKind::System, Ok(ConsumerOutput::Disk(system))),
            ],
            useful_samples: 48_000,
            events: vec![CaptureEvent {
                position: 24_000,
                wall_time: "2026-12-12 10:00:00".into(),
                kind: EventKind::Marker,
                track: None,
                note: None,
            }],
        };
        let db_path = root.path().join("r.db");
        let saved =
            save_session(output, &details(root.path(), &session_dir), &db_path).expect("saved");
        assert!(saved.wav_path.exists());
        assert!(saved.txt_path.exists());
        assert!((saved.duration_secs - 1.0).abs() < 1e-9);
        let reader = hound::WavReader::open(&saved.wav_path).expect("mix");
        assert_eq!(reader.duration(), 48_000);

        let db = Database::open(&db_path).expect("db");
        let entry = db.list_recordings().expect("list").remove(0);
        assert_eq!(entry.title.as_deref(), Some("Planificación"));
        assert_eq!(entry.source_app.as_deref(), Some("Google Meet"));
        assert_eq!(
            db.list_track_parts_for_recording(saved.recording_id)
                .expect("parts")
                .len(),
            2
        );
        let highlights = db
            .get_highlights_by_recording(saved.recording_id)
            .expect("marks");
        assert!(
            (highlights[0].timestamp_sec - 0.5).abs() < 1e-9,
            "useful time"
        );
        assert!(crate::capture::manifest::is_finished(&session_dir));
        let tracks = tracks_of_recording(&db, saved.recording_id).expect("tracks");
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].track, TrackKind::Mic);
    }

    #[test]
    fn processing_without_a_model_fails_but_keeps_the_audio() {
        let root = tempfile::tempdir().expect("tempdir");
        let session_dir = root.path().join("s");
        std::fs::create_dir_all(&session_dir).expect("dir");
        let mic = write_track(&session_dir, TrackKind::Mic, 0.2, 4_800);
        let output = EngineOutput {
            tracks: vec![(TrackKind::Mic, Ok(ConsumerOutput::Disk(mic)))],
            useful_samples: 4_800,
            events: Vec::new(),
        };
        let db_path = root.path().join("r.db");
        let saved =
            save_session(output, &details(root.path(), &session_dir), &db_path).expect("saved");
        let job = Job::new();
        let config = ProcessingConfig {
            db_path,
            whisper: None,
            language: "es".into(),
            ollama_model: None,
        };
        process_recording(
            saved.recording_id,
            &saved.tracks,
            &saved.txt_path,
            &config,
            &job,
        );
        assert!(matches!(job.snapshot().stage, Stage::Failed(_)));
        assert!(saved.wav_path.exists());
    }

    #[test]
    fn nothing_captured_is_an_error_not_an_empty_recording() {
        let root = tempfile::tempdir().expect("tempdir");
        let output = EngineOutput {
            tracks: vec![(
                TrackKind::Mic,
                Ok(ConsumerOutput::Disk(TrackFiles::default())),
            )],
            useful_samples: 0,
            events: Vec::new(),
        };
        let err = save_session(
            output,
            &details(root.path(), root.path()),
            &root.path().join("r.db"),
        )
        .expect_err("no audio");
        assert!(err.to_string().contains("No llegó audio"));
    }

    #[test]
    fn interrupted_session_is_recovered_without_touching_originals() {
        let root = tempfile::tempdir().expect("tempdir");
        let session_dir = root.path().join("sessions").join("crash");
        std::fs::create_dir_all(&session_dir).expect("dir");
        SessionManifest::new(
            "crash",
            "2026-12-12 09:00:00",
            CaptureMode::MicOnly,
            vec![ManifestTrack {
                kind: TrackKind::Mic,
                source: "mic".into(),
                device_label: "Mic".into(),
            }],
        )
        .write(&session_dir)
        .expect("manifest");
        // A part left open by a crash: header says 0 samples, the data is there.
        let part = session_dir.join("mic_0000.part");
        {
            let w =
                hound::WavWriter::create(&part, crate::capture::assemble::session_format().spec())
                    .expect("create");
            w.finalize().expect("finalize");
        }
        let mut bytes = std::fs::read(&part).expect("read");
        for _ in 0..9_600 {
            bytes.extend_from_slice(&1_000i16.to_le_bytes());
        }
        std::fs::write(&part, &bytes).expect("write");

        let db_path = root.path().join("r.db");
        let saved = recover_session(&session_dir, root.path(), &db_path).expect("recovered");
        assert!((saved.duration_secs - 0.2).abs() < 1e-9);
        assert_eq!(
            std::fs::read(&part).expect("read"),
            bytes,
            "original untouched"
        );
        assert!(session_dir.join("mic_0000.recovered.wav").exists());
        let db = Database::open(&db_path).expect("db");
        let entry = db.list_recordings().expect("list").remove(0);
        assert_eq!(entry.title.as_deref(), Some("Grabación recuperada"));
        assert!(
            crate::capture::recovery::find_unfinished(&root.path().join("sessions")).is_empty()
        );
    }
}
