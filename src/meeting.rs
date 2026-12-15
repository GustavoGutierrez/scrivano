//! Meeting metadata from the browser extension (Google Meet): title, code, participants
//! and the active-speaker timeline of a recording, plus the pure function that turns the
//! timeline into speaker names for transcript segments.
//!
//! Rows are keyed by the capture `session_id` and reach the recording through
//! `recording_sessions.recording_id`. Only recordings made with the bridge enabled have
//! them; everything else keeps the channel labels ("Micrófono" / "Sistema"). Nothing in
//! the recording or transcription path depends on this module succeeding.

use rusqlite::{params, Connection, OptionalExtension, Result};

/// Speaker events kept per capture session (about 5.5 h at one change per second).
pub const MAX_SPEAKER_EVENTS_PER_SESSION: i64 = 20_000;

/// Source of the metadata (only Google Meet in v1).
pub const SOURCE_GOOGLE_MEET: &str = "google_meet"; // i18n-ignore

/// Creates the tables (idempotent; called from `Database::init`).
pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meeting_sessions (
            session_id    TEXT PRIMARY KEY,
            source        TEXT NOT NULL DEFAULT 'google_meet',
            meet_code     TEXT NOT NULL,
            title         TEXT,
            url           TEXT,
            started_at_ms INTEGER,
            ended_at_ms   INTEGER,
            participants  TEXT NOT NULL DEFAULT '[]',
            created_at    TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE TABLE IF NOT EXISTS meeting_speaker_events (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id  TEXT NOT NULL,
            offset_sec  REAL NOT NULL,
            name        TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_meeting_speaker_events_session
            ON meeting_speaker_events(session_id, offset_sec);",
    )
}

/// Metadata of the meeting a capture session recorded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MeetingRecord {
    pub session_id: String,
    pub meet_code: String,
    pub title: Option<String>,
    pub url: Option<String>,
    pub started_at_ms: Option<i64>,
    pub ended_at_ms: Option<i64>,
    pub participants: Vec<String>,
}

/// One change of the active speaker, in useful seconds of the recording. `name: None`
/// means nobody was speaking from that moment.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeakerEvent {
    pub offset_sec: f64,
    pub name: Option<String>,
}

fn to_i64(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

/// Stores (or refreshes) the meeting of a capture session. Participants already stored
/// are kept when `record.participants` is empty.
pub fn upsert_meeting(conn: &Connection, record: &MeetingRecord) -> Result<()> {
    let participants = serde_json::to_string(&record.participants).unwrap_or_else(|_| "[]".into());
    conn.execute(
        "INSERT INTO meeting_sessions
            (session_id, source, meet_code, title, url, started_at_ms, ended_at_ms, participants)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(session_id) DO UPDATE SET
            meet_code = excluded.meet_code,
            title = COALESCE(excluded.title, meeting_sessions.title),
            url = COALESCE(excluded.url, meeting_sessions.url),
            started_at_ms = COALESCE(meeting_sessions.started_at_ms, excluded.started_at_ms),
            ended_at_ms = excluded.ended_at_ms,
            participants = CASE WHEN excluded.participants = '[]'
                THEN meeting_sessions.participants ELSE excluded.participants END",
        params![
            record.session_id,
            SOURCE_GOOGLE_MEET,
            record.meet_code,
            record.title,
            record.url,
            record.started_at_ms,
            record.ended_at_ms,
            participants,
        ],
    )?;
    Ok(())
}

/// Replaces the participant list of a session's meeting.
pub fn set_participants(conn: &Connection, session_id: &str, names: &[String]) -> Result<()> {
    let json = serde_json::to_string(names).unwrap_or_else(|_| "[]".into());
    conn.execute(
        "UPDATE meeting_sessions SET participants = ?1 WHERE session_id = ?2",
        params![json, session_id],
    )?;
    Ok(())
}

/// Marks the meeting of a session as ended.
pub fn set_ended(conn: &Connection, session_id: &str, ended_at_ms: u64) -> Result<()> {
    conn.execute(
        "UPDATE meeting_sessions SET ended_at_ms = ?1 WHERE session_id = ?2",
        params![to_i64(ended_at_ms), session_id],
    )?;
    Ok(())
}

/// Appends a speaker change. Returns `false` (nothing stored) once the session has
/// [`MAX_SPEAKER_EVENTS_PER_SESSION`] events.
pub fn insert_speaker_event(
    conn: &Connection,
    session_id: &str,
    offset_sec: f64,
    name: Option<&str>,
) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM meeting_speaker_events WHERE session_id = ?1",
        params![session_id],
        |row| row.get(0),
    )?;
    if count >= MAX_SPEAKER_EVENTS_PER_SESSION {
        return Ok(false);
    }
    let offset = if offset_sec.is_finite() {
        offset_sec.max(0.0)
    } else {
        0.0
    };
    conn.execute(
        "INSERT INTO meeting_speaker_events (session_id, offset_sec, name) VALUES (?1, ?2, ?3)",
        params![session_id, offset, name],
    )?;
    Ok(true)
}

fn record_from_row(row: &rusqlite::Row<'_>) -> Result<MeetingRecord> {
    let participants: String = row.get(6)?;
    Ok(MeetingRecord {
        session_id: row.get(0)?,
        meet_code: row.get(1)?,
        title: row.get(2)?,
        url: row.get(3)?,
        started_at_ms: row.get(4)?,
        ended_at_ms: row.get(5)?,
        participants: serde_json::from_str(&participants).unwrap_or_default(),
    })
}

const RECORD_COLUMNS: &str =
    "session_id, meet_code, title, url, started_at_ms, ended_at_ms, participants";

/// The meeting of a capture session, if any.
pub fn meeting_of_session(conn: &Connection, session_id: &str) -> Result<Option<MeetingRecord>> {
    conn.query_row(
        &format!("SELECT {RECORD_COLUMNS} FROM meeting_sessions WHERE session_id = ?1"),
        params![session_id],
        record_from_row,
    )
    .optional()
}

/// The meeting recorded by `recording_id` (through its capture session), if any.
pub fn meeting_of_recording(conn: &Connection, recording_id: i64) -> Result<Option<MeetingRecord>> {
    conn.query_row(
        &format!(
            "SELECT {} FROM meeting_sessions m
             JOIN recording_sessions s ON s.session_id = m.session_id
             WHERE s.recording_id = ?1",
            RECORD_COLUMNS
                .split(", ")
                .map(|c| format!("m.{c}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        params![recording_id],
        record_from_row,
    )
    .optional()
}

/// Speaker changes of a capture session in time order.
pub fn speaker_events(conn: &Connection, session_id: &str) -> Result<Vec<SpeakerEvent>> {
    let mut stmt = conn.prepare(
        "SELECT offset_sec, name FROM meeting_speaker_events
         WHERE session_id = ?1 ORDER BY offset_sec, id",
    )?;
    let rows = stmt.query_map(params![session_id], |row| {
        Ok(SpeakerEvent {
            offset_sec: row.get(0)?,
            name: row.get(1)?,
        })
    })?;
    rows.collect()
}

/// Speaker timeline of a recording; empty when it has none (no bridge, old recording).
pub fn timeline_of_recording(conn: &Connection, recording_id: i64) -> Result<Vec<SpeakerEvent>> {
    let session: Option<String> = conn
        .query_row(
            "SELECT session_id FROM recording_sessions WHERE recording_id = ?1",
            params![recording_id],
            |row| row.get(0),
        )
        .optional()?;
    match session {
        Some(session) => speaker_events(conn, &session),
        None => Ok(Vec::new()),
    }
}

/// Deletes everything stored about the meeting of a session (discarded capture).
pub fn delete_session(conn: &Connection, session_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM meeting_speaker_events WHERE session_id = ?1",
        params![session_id],
    )?;
    conn.execute(
        "DELETE FROM meeting_sessions WHERE session_id = ?1",
        params![session_id],
    )?;
    Ok(())
}

/// Deletes the meeting rows of every capture session of a recording (permanent delete:
/// participant names are personal data).
pub fn delete_for_recording(conn: &Connection, recording_id: i64) -> Result<()> {
    for table in ["meeting_speaker_events", "meeting_sessions"] {
        conn.execute(
            &format!(
                "DELETE FROM {table} WHERE session_id IN
                 (SELECT session_id FROM recording_sessions WHERE recording_id = ?1)"
            ),
            params![recording_id],
        )?;
    }
    Ok(())
}

// ── Speaker assignment (pure) ────────────────────────────────────────────────

/// Name of the speaker who talked for most of each `(start, end)` segment, from the
/// timeline `events` (each event lasts until the next one; the last one never ends).
///
/// - No overlap with a named speaker → `None` (the caller keeps its current label).
/// - Ties go to the speaker whose span starts first.
/// - An empty timeline gives `None` for every segment, i.e. today's labels.
pub fn assign_speakers(segments: &[(f64, f64)], events: &[SpeakerEvent]) -> Vec<Option<String>> {
    let mut sorted: Vec<&SpeakerEvent> =
        events.iter().filter(|e| e.offset_sec.is_finite()).collect();
    sorted.sort_by(|a, b| a.offset_sec.total_cmp(&b.offset_sec));
    // (start, end, name) spans of named speakers.
    let spans: Vec<(f64, f64, &str)> = sorted
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let name = e.name.as_deref().map(str::trim).filter(|n| !n.is_empty())?;
            let end = sorted
                .get(i + 1)
                .map(|next| next.offset_sec)
                .unwrap_or(f64::INFINITY);
            (end > e.offset_sec).then_some((e.offset_sec, end, name))
        })
        .collect();
    segments
        .iter()
        .map(|&(start, end)| {
            if !(start.is_finite() && end.is_finite()) || end <= start {
                return None;
            }
            // Total overlap per name, in order of first span.
            let mut totals: Vec<(&str, f64)> = Vec::new();
            for &(s, e, name) in &spans {
                let overlap = end.min(e) - start.max(s);
                if overlap <= 0.0 {
                    continue;
                }
                match totals.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, total)) => *total += overlap,
                    None => totals.push((name, overlap)),
                }
            }
            let mut best: Option<(&str, f64)> = None;
            for (name, total) in totals {
                if best.is_none_or(|(_, b)| total > b) {
                    best = Some((name, total));
                }
            }
            best.map(|(name, _)| name.to_string())
        })
        .collect()
}

/// Voice key of a segment of `track`: the system track takes the assigned participant
/// name; everything else (the microphone is the local person) keeps `default`.
pub fn speaker_label_for<'a>(
    track: crate::capture::TrackKind,
    default: &'a str,
    assigned: Option<&'a str>,
) -> &'a str {
    match (track, assigned) {
        (crate::capture::TrackKind::System, Some(name)) => name,
        _ => default,
    }
}

/// Whether a capture session has meeting metadata.
pub fn exists_for_session(conn: &Connection, session_id: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM meeting_sessions WHERE session_id = ?1)",
        params![session_id],
        |row| row.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::TrackKind;
    use crate::database::{Database, NewRecording};

    fn ev(offset_sec: f64, name: Option<&str>) -> SpeakerEvent {
        SpeakerEvent {
            offset_sec,
            name: name.map(str::to_string),
        }
    }

    fn names(v: Vec<Option<String>>) -> Vec<Option<String>> {
        v
    }

    fn expected(v: &[Option<&str>]) -> Vec<Option<String>> {
        v.iter().map(|n| n.map(str::to_string)).collect()
    }

    #[test]
    fn empty_timeline_keeps_current_labels() {
        let segments = [(0.0, 2.0), (2.0, 5.0)];
        assert_eq!(assign_speakers(&segments, &[]), vec![None, None]);
        assert_eq!(
            speaker_label_for(TrackKind::System, "Sistema", None),
            "Sistema"
        );
        assert_eq!(
            speaker_label_for(TrackKind::Mic, "Micrófono", None),
            "Micrófono"
        );
    }

    #[test]
    fn majority_overlap_wins() {
        let timeline = [ev(0.0, Some("Ana")), ev(3.0, Some("Bob")), ev(10.0, None)];
        let segments = [
            (0.0, 2.0),
            (2.0, 6.0),
            (2.5, 3.5),
            (9.0, 12.0),
            (11.0, 13.0),
        ];
        assert_eq!(
            names(assign_speakers(&segments, &timeline)),
            expected(&[
                Some("Ana"),
                Some("Bob"), // 1 s Ana, 3 s Bob
                Some("Ana"), // tie 0.5/0.5: the earlier span
                Some("Bob"), // 1 s Bob, then nobody
                None,        // only silence
            ])
        );
    }

    #[test]
    fn repeated_speakers_add_up_and_order_does_not_matter() {
        let timeline = [
            ev(4.0, Some("Ana")),
            ev(0.0, Some("Ana")),
            ev(1.0, Some("Bob")),
            ev(2.5, Some("Ana")),
        ];
        // 0–1 Ana, 1–2.5 Bob, 2.5–∞ Ana: Ana 1 + 1.5, Bob 1.5.
        assert_eq!(
            names(assign_speakers(&[(0.0, 4.0)], &timeline)),
            expected(&[Some("Ana")])
        );
    }

    #[test]
    fn segments_before_the_first_event_or_degenerate_get_nothing() {
        let timeline = [ev(5.0, Some("Ana"))];
        assert_eq!(
            names(assign_speakers(
                &[(0.0, 4.0), (3.0, 3.0), (f64::NAN, 1.0), (4.0, 6.0)],
                &timeline
            )),
            expected(&[None, None, None, Some("Ana")])
        );
        // Blank names count as nobody.
        assert_eq!(
            assign_speakers(&[(0.0, 1.0)], &[ev(0.0, Some("  "))]),
            vec![None]
        );
    }

    #[test]
    fn only_system_segments_take_names() {
        assert_eq!(
            speaker_label_for(TrackKind::System, "Sistema", Some("Laura")),
            "Laura"
        );
        assert_eq!(
            speaker_label_for(TrackKind::Mic, "Micrófono", Some("Laura")),
            "Micrófono"
        );
    }

    fn setup() -> (tempfile::TempDir, Database, i64) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("m.db")).expect("open");
        let rid = db
            .insert_recording(NewRecording {
                filename: "a",
                filepath: "/r/a",
                created_at: "2026-12-15 10:00:00",
                duration_secs: 60.0,
                ollama_used: false,
                ollama_model: None,
                title: None,
                tags: None,
            })
            .expect("recording");
        db.insert_recording_session("s1", "/r/s1").expect("session");
        db.link_session_to_recording("s1", rid).expect("link");
        (dir, db, rid)
    }

    #[test]
    fn meeting_crud_through_the_recording() {
        let (_d, db, rid) = setup();
        let conn = db.conn();
        assert_eq!(meeting_of_recording(conn, rid).expect("none"), None);
        assert!(timeline_of_recording(conn, rid).expect("empty").is_empty());
        upsert_meeting(
            conn,
            &MeetingRecord {
                session_id: "s1".into(),
                meet_code: "abc-defg-hij".into(),
                title: Some("Sync".into()),
                url: Some("https://meet.google.com/abc-defg-hij".into()),
                started_at_ms: Some(10),
                ended_at_ms: None,
                participants: vec!["Ana".into()],
            },
        )
        .expect("insert");
        // A second start keeps the first start time and the participants.
        upsert_meeting(
            conn,
            &MeetingRecord {
                session_id: "s1".into(),
                meet_code: "abc-defg-hij".into(),
                started_at_ms: Some(99),
                ..Default::default()
            },
        )
        .expect("update");
        set_participants(conn, "s1", &["Ana".into(), "Bob".into()]).expect("participants");
        set_ended(conn, "s1", 500).expect("ended");
        insert_speaker_event(conn, "s1", 2.0, Some("Bob")).expect("event");
        insert_speaker_event(conn, "s1", 1.0, Some("Ana")).expect("event");
        insert_speaker_event(conn, "s1", -3.0, None).expect("event");
        let meeting = meeting_of_recording(conn, rid).expect("q").expect("some");
        assert_eq!(meeting.title.as_deref(), Some("Sync"));
        assert_eq!(meeting.started_at_ms, Some(10));
        assert_eq!(meeting.ended_at_ms, Some(500));
        assert_eq!(meeting.participants, vec!["Ana", "Bob"]);
        assert_eq!(
            timeline_of_recording(conn, rid).expect("timeline"),
            vec![ev(0.0, None), ev(1.0, Some("Ana")), ev(2.0, Some("Bob"))]
        );
        delete_session(conn, "s1").expect("delete");
        assert!(!exists_for_session(conn, "s1").expect("exists"));
        assert!(speaker_events(conn, "s1").expect("events").is_empty());
    }

    #[test]
    fn speaker_events_are_capped_per_session() {
        let (_d, db, _) = setup();
        let conn = db.conn();
        conn.execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {MAX_SPEAKER_EVENTS_PER_SESSION})
             INSERT INTO meeting_speaker_events (session_id, offset_sec, name) SELECT 's1', i, 'x' FROM n;"
        ))
        .expect("fill");
        assert!(!insert_speaker_event(conn, "s1", 1.0, Some("y")).expect("capped"));
        assert!(insert_speaker_event(conn, "s2", 1.0, Some("y")).expect("other session"));
    }

    #[test]
    fn permanent_delete_removes_meeting_rows() {
        let (_d, db, rid) = setup();
        upsert_meeting(
            db.conn(),
            &MeetingRecord {
                session_id: "s1".into(),
                meet_code: "abc-defg-hij".into(),
                ..Default::default()
            },
        )
        .expect("meeting");
        insert_speaker_event(db.conn(), "s1", 1.0, Some("Ana")).expect("event");
        db.delete_permanently(rid).expect("delete");
        assert!(!exists_for_session(db.conn(), "s1").expect("exists"));
        assert!(speaker_events(db.conn(), "s1").expect("events").is_empty());
    }

    #[test]
    fn migration_is_idempotent_on_a_legacy_database() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&path).expect("legacy");
            conn.execute_batch(
                "CREATE TABLE recordings (id INTEGER PRIMARY KEY AUTOINCREMENT, filename TEXT NOT NULL,
                 filepath TEXT NOT NULL, created_at TEXT NOT NULL, duration_secs REAL NOT NULL,
                 ollama_used INTEGER NOT NULL DEFAULT 0, ollama_model TEXT);",
            )
            .expect("schema");
        }
        Database::open(&path).expect("first open migrates");
        let db = Database::open(&path).expect("second open is a no-op");
        migrate(db.conn()).expect("again");
        assert!(!exists_for_session(db.conn(), "any").expect("table exists"));
    }
}
