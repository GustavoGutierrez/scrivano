//! What happens after "Finalizar" (spec §2.5): the audio is saved first, always; text and
//! AI come afterwards, in the background, with per-stage progress, cancel and retry.
//!
//! 1. [`save_session`]: closes the capture, writes the listening mix into the
//!    recording's own folder (`recording.wav`, see [`crate::recording_folder`]; sessions
//!    of older recordings still get a flat `grabacion_<ts>.wav`), registers the
//!    recording, its parts, events and markers.
//!    From here on the meeting is playable even if nothing else works.
//! 2. The text and the AI results are jobs of the notebook worker
//!    (`notebook::worker`): resumable, cancellable and never in the way of a capture.
//!
//! [`recover_session`] runs step 1 for a session interrupted by a crash.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};

use crate::capture::assemble::{write_mix, PartRef, TrackSource};
use crate::capture::engine::{lock, ConsumerOutput, EngineOutput};
use crate::capture::manifest::{mark_finished, SessionManifest};
use crate::capture::recovery::{gaps, repair_session, scan_session};
use crate::capture::{samples_to_secs, CaptureEvent, EventKind, TrackKind, SAMPLE_RATE};
use crate::database::{Database, NewRecording, RecordingEventRow};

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

/// Stage of the saving job (the text is created afterwards by the notebook worker).
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    SavingAudio,
    /// The audio is saved and its transcription queued.
    Done,
    /// The audio could not be saved.
    Failed(String),
}

impl Stage {
    pub fn is_running(&self) -> bool {
        matches!(self, Stage::SavingAudio)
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

/// File name stored in the database, transcript and mix of the recording captured in
/// `details.session_dir`: inside it when it is a per-recording folder, else the flat
/// layout of older recordings in the recordings folder.
fn recording_paths(details: &SaveDetails) -> (String, PathBuf, PathBuf) {
    use crate::recording_folder::{is_recording_folder, MIX_FILE, TRANSCRIPT_FILE};
    let dir = &details.session_dir;
    match dir.file_name().and_then(|n| n.to_str()) {
        Some(name) if is_recording_folder(dir) => (
            name.to_string(),
            dir.join(TRANSCRIPT_FILE),
            dir.join(MIX_FILE),
        ),
        _ => legacy_recording_paths(&details.recordings_folder),
    }
}

/// Flat-layout paths (`grabacion_<ts>.*`) that do not overwrite an existing recording.
fn legacy_recording_paths(folder: &Path) -> (String, PathBuf, PathBuf) {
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

/// `title_source` of a title typed in "Nueva grabación" (the AI never replaces it).
const TITLE_FROM_USER: &str = "user";
/// `title_source` of the Google Meet title from the browser extension (kept as well).
const TITLE_FROM_MEETING: &str = "meeting";

/// Title a new recording starts with: the one typed before recording, else the title of
/// the Meet call it recorded. `None` leaves it to the AI.
fn initial_title(typed: Option<&str>, meeting: Option<&str>) -> Option<(String, &'static str)> {
    let clean = |t: Option<&str>| {
        t.map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    };
    clean(typed)
        .map(|t| (t, TITLE_FROM_USER))
        .or_else(|| clean(meeting).map(|t| (t, TITLE_FROM_MEETING)))
}

/// Writes the mix and registers the recording (shared by finish and recovery).
fn register_recording(
    details: &SaveDetails,
    tracks: Vec<TrackSource>,
    duration_samples: u64,
    events: &[CaptureEvent],
    db_path: &Path,
) -> Result<SavedRecording> {
    std::fs::create_dir_all(&details.recordings_folder).context(crate::tr!(
        es: "No se pudo crear la carpeta de grabaciones",
        en: "Could not create the recordings folder"
    ))?;
    let (filename, txt_path, wav_path) = recording_paths(details);
    write_mix(&tracks, &wav_path).context(crate::tr!(
        es: "No se pudo guardar el audio mezclado",
        en: "Could not save the mixed audio"
    ))?;
    // The transcript file exists from the start: the library and exports rely on it.
    // Created empty, never truncated (a recovery may register a folder again).
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&txt_path)
        .context(crate::tr!(
            es: "No se pudo crear el archivo de texto",
            en: "Could not create the text file"
        ))?;

    let db = Database::open(&db_path.to_path_buf()).context(crate::tr!(
        es: "No se pudo abrir la biblioteca",
        en: "Could not open the library"
    ))?;
    let duration_secs = samples_to_secs(duration_samples);
    let txt = txt_path.to_string_lossy().into_owned();
    // A Meet call recorded with the browser extension names the recording when nothing
    // was typed (whether it started by hand or automatically).
    let meeting_title = crate::meeting::meeting_of_session(db.conn(), &details.session_id)
        .unwrap_or_else(|e| {
            eprintln!("[processing] no se pudo leer la reunión de la sesión: {e}");
            None
        })
        .and_then(|m| m.title);
    let title = initial_title(details.title.as_deref(), meeting_title.as_deref());
    let recording_id = db.insert_recording(NewRecording {
        filename: &filename,
        filepath: &txt,
        created_at: &details.created_at,
        duration_secs,
        ollama_used: false,
        ollama_model: None,
        title: title.as_ref().map(|(t, _)| t.as_str()),
        tags: None,
    })?;
    if let Some((_, source)) = &title {
        // The AI only names recordings without a title or with one it wrote itself.
        db.set_title_source(recording_id, source)?;
    }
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
            crate::moments::insert_for_recording(
                db.conn(),
                recording_id,
                Some(&details.session_id),
                samples_to_secs(event.position),
                crate::moments::MomentKind::None,
                event.note.as_deref(),
                crate::moments::MomentSource::App,
            )?;
        }
    }
    mark_finished(&details.session_dir, Some(recording_id)).context(crate::tr!(
        es: "No se pudo marcar la sesión como guardada",
        en: "Could not mark the session as saved"
    ))?;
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
            Err(e) => errors.push(format!("{}: {e}", track.display_label())),
        }
    }
    if tracks.is_empty() {
        anyhow::bail!(if errors.is_empty() {
            crate::tr!(
                es: "No llegó audio de ninguna fuente, así que no hay nada que guardar.",
                en: "No audio arrived from any source, so there is nothing to save."
            )
            .to_string()
        } else {
            let errors = errors.join("; ");
            crate::trf!(
                es: "No se pudo guardar el audio ({errors}).",
                en: "Could not save the audio ({errors})."
            )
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
    let scan = scan_session(session_dir).context(crate::tr!(
        es: "No se pudo leer la grabación interrumpida",
        en: "Could not read the interrupted recording"
    ))?;
    if !scan.has_audio() {
        anyhow::bail!(crate::tr!(
            es: "La grabación interrumpida no tiene audio que se pueda recuperar.",
            en: "The interrupted recording has no audio that can be recovered."
        ));
    }
    let repaired = repair_session(&scan).context(crate::tr!(
        es: "No se pudo reparar una parte del audio",
        en: "Could not repair part of the audio"
    ))?;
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
                note: Some({
                    let secs = samples_to_secs(end - start);
                    crate::trf!(
                        es: "Sin audio recuperable durante {secs:.1} s",
                        en: "No recoverable audio for {secs:.1} s"
                    )
                }),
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
                .unwrap_or_else(|| {
                    crate::tr!(es: "Grabación recuperada", en: "Recovered recording").to_string()
                }),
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
    fn typed_title_wins_then_the_meeting_title() {
        assert_eq!(
            initial_title(Some("Retro"), Some("Weekly sync")),
            Some(("Retro".to_string(), TITLE_FROM_USER))
        );
        assert_eq!(
            initial_title(Some("  "), Some(" Weekly sync ")),
            Some(("Weekly sync".to_string(), TITLE_FROM_MEETING))
        );
        assert_eq!(initial_title(None, Some("")), None);
        assert_eq!(initial_title(None, None), None);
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
        let moments = crate::moments::of_recording(db.conn(), saved.recording_id).expect("marks");
        assert_eq!(moments.len(), 1);
        assert!((moments[0].offset_sec - 0.5).abs() < 1e-9, "useful time");
        assert_eq!(moments[0].source, crate::moments::MomentSource::App);
        assert!(crate::capture::manifest::is_finished(&session_dir));
        let tracks = tracks_of_recording(&db, saved.recording_id).expect("tracks");
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].track, TrackKind::Mic);
    }

    fn two_track_output(dir: &Path) -> EngineOutput {
        let mic = write_track(dir, TrackKind::Mic, 0.2, 48_000);
        let system = write_track(dir, TrackKind::System, 0.4, 24_000);
        EngineOutput {
            tracks: vec![
                (TrackKind::Mic, Ok(ConsumerOutput::Disk(mic))),
                (TrackKind::System, Ok(ConsumerOutput::Disk(system))),
            ],
            useful_samples: 48_000,
            events: Vec::new(),
        }
    }

    #[test]
    fn new_recordings_keep_everything_in_their_folder_until_deleted() {
        use crate::recording_folder::{
            create_recording_folder, mix_path_for_transcript, remove_recording_files, MIX_FILE,
            TRANSCRIPT_FILE,
        };
        let root = tempfile::tempdir().expect("tempdir");
        let start = chrono::NaiveDate::from_ymd_opt(2026, 12, 13)
            .and_then(|d| d.and_hms_opt(14, 5, 0))
            .expect("date");
        let mut ids = vec!["k3f9x2", "aaaaaa"];
        let other =
            create_recording_folder(root.path(), start, || ids.pop().expect("id").to_string())
                .expect("first folder");
        let dir =
            create_recording_folder(root.path(), start, || ids.pop().expect("id").to_string())
                .expect("second folder");
        assert_eq!(dir, root.path().join("2026-12-13_1405_k3f9x2"));
        std::fs::write(other.join(MIX_FILE), "other").expect("other recording");
        std::fs::write(root.path().join("grabacion_1.wav"), "old").expect("old recording");

        // Save: mix, transcript, raw tracks and markers all inside the folder.
        let output = two_track_output(&dir);
        let db_path = root.path().join("r.db");
        let saved = save_session(output, &details(root.path(), &dir), &db_path).expect("saved");
        assert_eq!(saved.wav_path, dir.join(MIX_FILE));
        assert_eq!(saved.txt_path, dir.join(TRANSCRIPT_FILE));
        for name in [MIX_FILE, TRANSCRIPT_FILE, "mic_0000.wav", "system_0000.wav"] {
            assert!(dir.join(name).exists(), "{name}");
        }
        assert!(crate::capture::manifest::is_finished(&dir));
        assert!(
            !root.path().join("sessions").exists(),
            "no shared sessions folder"
        );

        // Database paths and the playback lookup point into the folder.
        let db = Database::open(&db_path).expect("db");
        let entry = db.list_recordings().expect("list").remove(0);
        assert_eq!(entry.filepath, dir.join(TRANSCRIPT_FILE).to_string_lossy());
        assert_eq!(entry.filename, "2026-12-13_1405_k3f9x2");
        assert_eq!(mix_path_for_transcript(&entry.filepath), dir.join(MIX_FILE));
        let tracks = tracks_of_recording(&db, entry.id).expect("tracks");
        assert!(tracks
            .iter()
            .flat_map(|t| &t.parts)
            .all(|p| p.path.starts_with(&dir)));
        // The player's single-track copy is written next to the parts.
        let isolated = crate::capture::assemble::isolated_track_path(
            &crate::capture::assemble::session_dir_of(&tracks[0]).expect("dir"),
            TrackKind::Mic,
        );
        assert!(isolated.starts_with(&dir));

        // Trash then permanent delete: the whole folder goes, nothing else.
        db.move_to_trash(&[entry.id]).expect("trash");
        let files = db.delete_permanently(entry.id).expect("delete");
        assert!(!db.is_filepath_in_use(&entry.filepath).expect("query"));
        let report = remove_recording_files(
            Path::new(&entry.filepath),
            &files,
            &[root.path().to_path_buf()],
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.removed_folder.as_deref(), Some(dir.as_path()));
        assert!(!dir.exists());
        assert!(root.path().is_dir() && db_path.exists());
        assert!(other.join(MIX_FILE).exists());
        assert!(root.path().join("grabacion_1.wav").exists());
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
        assert!(
            root.path().join(&entry.filename).exists(),
            "flat layout kept"
        );
    }

    #[test]
    fn interrupted_per_recording_folder_is_recovered_in_place() {
        let root = tempfile::tempdir().expect("tempdir");
        let dir = root.path().join("2026-12-13_1405_k3f9x2");
        std::fs::create_dir_all(&dir).expect("dir");
        SessionManifest::new(
            "crash",
            "2026-12-13 14:05:00",
            CaptureMode::MicOnly,
            vec![ManifestTrack {
                kind: TrackKind::Mic,
                source: "mic".into(),
                device_label: "Mic".into(),
            }],
        )
        .write(&dir)
        .expect("manifest");
        write_track(&dir, TrackKind::Mic, 0.3, 9_600);
        let found = crate::capture::recovery::find_unfinished_sessions(root.path());
        assert_eq!(found, vec![dir.clone()]);

        let db_path = root.path().join("r.db");
        let saved = recover_session(&dir, root.path(), &db_path).expect("recovered");
        assert_eq!(saved.wav_path, dir.join(crate::recording_folder::MIX_FILE));
        assert!(saved.wav_path.exists() && saved.txt_path.starts_with(&dir));
        assert!(crate::capture::recovery::find_unfinished_sessions(root.path()).is_empty());
    }
}
