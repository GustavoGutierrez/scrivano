//! Meeting metadata from the browser extension (Google Meet): title, code, participants,
//! your own name and the active-speaker timeline of a recording, plus the pure functions
//! that turn the timeline into speaker names for transcript segments.
//!
//! The timeline is a list of speaker *sets* (several people can speak at once): one row
//! of `meeting_speaker_events` per change, with the whole set as a JSON array in
//! `names_json` and its first name in the legacy `name` column. Rows written before sets
//! existed (app 2.2.0) have no `names_json` and read as a one-name set (or nobody).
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
    )?;
    // Added in 2.2.1 (your own name; several speakers at once).
    add_column_if_missing(conn, "meeting_sessions", "self_name", "TEXT")?;
    add_column_if_missing(conn, "meeting_speaker_events", "names_json", "TEXT")
}

fn add_column_if_missing(conn: &Connection, table: &str, column: &str, kind: &str) -> Result<()> {
    let exists: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)"),
        params![column],
        |row| row.get(0),
    )?;
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
    }
    Ok(())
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
    /// The name Meet shows for the person who recorded (their microphone track).
    pub self_name: Option<String>,
}

/// One change of who is speaking, in useful seconds of the recording. An empty `names`
/// means nobody was speaking from that moment; several names, people talking at once.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeakerEvent {
    pub offset_sec: f64,
    pub names: Vec<String>,
}

impl SpeakerEvent {
    /// Trimmed, non-blank names without repeats, in their order.
    fn clean_names(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for name in self.names.iter().map(|n| n.trim()) {
            if !name.is_empty() && !out.contains(&name) {
                out.push(name);
            }
        }
        out
    }
}

/// Order-independent identity of a set of names.
fn set_key(names: &[&str]) -> Vec<String> {
    let mut key: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    key.sort();
    key
}

/// Finite events in time order (stable: equal offsets keep their order).
fn sorted_events(events: &[SpeakerEvent]) -> Vec<&SpeakerEvent> {
    let mut sorted: Vec<&SpeakerEvent> =
        events.iter().filter(|e| e.offset_sec.is_finite()).collect();
    sorted.sort_by(|a, b| a.offset_sec.total_cmp(&b.offset_sec));
    sorted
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
            (session_id, source, meet_code, title, url, started_at_ms, ended_at_ms, participants,
             self_name)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(session_id) DO UPDATE SET
            meet_code = excluded.meet_code,
            self_name = COALESCE(excluded.self_name, meeting_sessions.self_name),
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
            record.self_name,
        ],
    )?;
    Ok(())
}

/// Stores the name of the person who recorded (from the extension).
pub fn set_self_name(conn: &Connection, session_id: &str, name: &str) -> Result<()> {
    conn.execute(
        "UPDATE meeting_sessions SET self_name = ?1 WHERE session_id = ?2",
        params![name, session_id],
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

/// Appends a change of the speaker set (`names` empty: nobody). Returns `false` (nothing
/// stored) once the session has [`MAX_SPEAKER_EVENTS_PER_SESSION`] events.
pub fn insert_speaker_event(
    conn: &Connection,
    session_id: &str,
    offset_sec: f64,
    names: &[String],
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
    let names_json = serde_json::to_string(names).unwrap_or_else(|_| "[]".into());
    conn.execute(
        "INSERT INTO meeting_speaker_events (session_id, offset_sec, name, names_json)
         VALUES (?1, ?2, ?3, ?4)",
        params![session_id, offset, names.first(), names_json],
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
        self_name: row.get(7)?,
    })
}

const RECORD_COLUMNS: &str =
    "session_id, meet_code, title, url, started_at_ms, ended_at_ms, participants, self_name";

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
        "SELECT offset_sec, name, names_json FROM meeting_speaker_events
         WHERE session_id = ?1 ORDER BY offset_sec, id",
    )?;
    let rows = stmt.query_map(params![session_id], |row| {
        let name: Option<String> = row.get(1)?;
        let names_json: Option<String> = row.get(2)?;
        // Rows from before speaker sets (or unreadable sets) use the single name.
        let names = names_json
            .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
            .unwrap_or_else(|| name.into_iter().collect());
        Ok(SpeakerEvent {
            offset_sec: row.get(0)?,
            names,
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

/// `(start, end, names)` spans of the non-empty sets of `events` (each event lasts
/// until the next one; the last one never ends).
fn set_spans(events: &[SpeakerEvent]) -> Vec<(f64, f64, Vec<&str>)> {
    let sorted = sorted_events(events);
    sorted
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let names = e.clean_names();
            if names.is_empty() {
                return None;
            }
            let end = sorted
                .get(i + 1)
                .map(|next| next.offset_sec)
                .unwrap_or(f64::INFINITY);
            (end > e.offset_sec).then_some((e.offset_sec, end, names))
        })
        .collect()
}

/// The speaker set that talked for most of each `(start, end)` segment, from the
/// timeline `events`. Sets with the same names in another order are the same set (the
/// order of its first appearance is kept).
///
/// - No overlap with anybody → `None` (the caller keeps its current label).
/// - Ties go to the set whose span starts first.
/// - An empty timeline gives `None` for every segment, i.e. today's labels.
pub fn assign_speakers(
    segments: &[(f64, f64)],
    events: &[SpeakerEvent],
) -> Vec<Option<Vec<String>>> {
    let spans = set_spans(events);
    let keyed: Vec<(f64, f64, &Vec<&str>, Vec<String>)> = spans
        .iter()
        .map(|(s, e, names)| (*s, *e, names, set_key(names)))
        .collect();
    segments
        .iter()
        .map(|&(start, end)| {
            if !(start.is_finite() && end.is_finite()) || end <= start {
                return None;
            }
            // Total overlap per set, in order of first span.
            let mut totals: Vec<(&Vec<String>, &Vec<&str>, f64)> = Vec::new();
            for (s, e, names, key) in &keyed {
                let overlap = end.min(*e) - start.max(*s);
                if overlap <= 0.0 {
                    continue;
                }
                match totals.iter_mut().find(|(k, _, _)| *k == key) {
                    Some((_, _, total)) => *total += overlap,
                    None => totals.push((key, names, overlap)),
                }
            }
            let mut best: Option<(&Vec<&str>, f64)> = None;
            for (_, names, total) in totals {
                if best.is_none_or(|(_, b)| total > b) {
                    best = Some((names, total));
                }
            }
            best.map(|(names, _)| names.iter().map(|n| n.to_string()).collect())
        })
        .collect()
}

/// Offsets where the speaker set changes (repeats of the same set are not changes),
/// in time order. The first event is always a change.
pub fn set_change_offsets(events: &[SpeakerEvent]) -> Vec<f64> {
    let mut out = Vec::new();
    let mut previous: Option<Vec<String>> = None;
    for event in sorted_events(events) {
        let key = set_key(&event.clean_names());
        if previous.as_ref() != Some(&key) {
            out.push(event.offset_sec);
            previous = Some(key);
        }
    }
    out
}

/// Label of a speaker set: the name, or the names joined in the interface language
/// ("Ana y Luis", "Ana, Luis y Marta").
pub fn speaker_set_label(names: &[String]) -> String {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    crate::i18n::join_names(&names)
}

/// Voice key of a segment of `track`: the system track takes the assigned participant
/// label; the microphone (the local person) takes `self_name` when the extension
/// reported it; everything else keeps `default`.
pub fn speaker_label_for<'a>(
    track: crate::capture::TrackKind,
    default: &'a str,
    assigned: Option<&'a str>,
    self_name: Option<&'a str>,
) -> &'a str {
    use crate::capture::TrackKind;
    match (track, assigned, self_name.map(str::trim)) {
        (TrackKind::System, Some(name), _) => name,
        (TrackKind::Mic, _, Some(me)) if !me.is_empty() => me,
        _ => default,
    }
}

// ── Meeting card of the recording view (pure) ──────────────────────────────

/// Approximate speaking time per named speaker, in seconds, longest first (ties keep
/// the order in which they first spoke). Each event lasts until the next one; the last
/// one lasts until `until_sec` (the useful length of the recording), and nothing after
/// `until_sec` counts. Every name of a set gets the time; blank names mean nobody.
pub fn speaking_times(events: &[SpeakerEvent], until_sec: f64) -> Vec<(String, f64)> {
    if !until_sec.is_finite() || until_sec <= 0.0 {
        return Vec::new();
    }
    let sorted = sorted_events(events);
    let mut totals: Vec<(String, f64)> = Vec::new();
    for (i, event) in sorted.iter().enumerate() {
        let start = event.offset_sec.max(0.0);
        let end = sorted
            .get(i + 1)
            .map_or(until_sec, |next| next.offset_sec)
            .min(until_sec);
        let span = end - start;
        if span <= 0.0 {
            continue;
        }
        // Everyone in a set was heard for the whole span.
        for name in event.clean_names() {
            match totals.iter_mut().find(|(n, _)| n == name) {
                Some((_, total)) => *total += span,
                None => totals.push((name.to_string(), span)),
            }
        }
    }
    // Stable sort: ties stay in order of first appearance.
    totals.sort_by(|a, b| b.1.total_cmp(&a.1));
    totals
}

/// One person of the meeting card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParticipantView {
    pub name: String,
    /// Whole seconds heard speaking; `None` when under one second or unknown.
    pub speaking_secs: Option<u64>,
}

/// What the "Reunión de Google Meet" card of a recording shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingCardView {
    /// Meeting title, or the meeting code when it has no title.
    pub heading: String,
    /// Meeting code, only when the heading is the title (never shown twice).
    pub code: Option<String>,
    /// Start of the meeting (Unix milliseconds).
    pub started_at_ms: Option<i64>,
    /// Length of the meeting, once it has ended.
    pub duration_secs: Option<u64>,
    /// Listed participants in order, then people heard speaking who were not listed.
    pub participants: Vec<ParticipantView>,
}

/// Builds the meeting card from the stored meeting and its [`speaking_times`].
pub fn meeting_card(record: &MeetingRecord, speaking: &[(String, f64)]) -> MeetingCardView {
    let code = record.meet_code.trim().to_string();
    let title = record
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let (heading, code) = match title {
        Some(title) => (title.to_string(), Some(code).filter(|c| !c.is_empty())),
        None => (code, None),
    };
    let duration_secs = match (record.started_at_ms, record.ended_at_ms) {
        (Some(start), Some(end)) if end > start => Some(((end - start) / 1000) as u64),
        _ => None,
    };
    let seconds_of = |name: &str| {
        speaking
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, s)| s.floor() as u64)
            .filter(|s| *s > 0)
    };
    let mut participants: Vec<ParticipantView> = Vec::new();
    let listed = record.participants.iter().map(|n| n.trim());
    let heard = speaking.iter().map(|(n, _)| n.trim());
    for (name, from_list) in listed.map(|n| (n, true)).chain(heard.map(|n| (n, false))) {
        if name.is_empty() || participants.iter().any(|p| p.name == name) {
            continue;
        }
        let speaking_secs = seconds_of(name);
        if from_list || speaking_secs.is_some() {
            participants.push(ParticipantView {
                name: name.to_string(),
                speaking_secs,
            });
        }
    }
    MeetingCardView {
        heading,
        code,
        started_at_ms: record.started_at_ms,
        duration_secs,
        participants,
    }
}

/// Chip text of a participant: the name, plus the approximate speaking time.
pub fn participant_label(participant: &ParticipantView) -> String {
    match participant.speaking_secs {
        Some(secs) => format!(
            "{} · {}",
            participant.name,
            crate::models::download::format_duration(secs)
        ),
        None => participant.name.clone(),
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
            names: name.map(str::to_string).into_iter().collect(),
        }
    }

    fn evs(offset_sec: f64, names: &[&str]) -> SpeakerEvent {
        SpeakerEvent {
            offset_sec,
            names: names.iter().map(|n| n.to_string()).collect(),
        }
    }

    /// Assigned sets as text: one name as is, several joined with "+".
    fn names(v: Vec<Option<Vec<String>>>) -> Vec<Option<String>> {
        v.into_iter().map(|set| set.map(|s| s.join("+"))).collect()
    }

    fn expected(v: &[Option<&str>]) -> Vec<Option<String>> {
        v.iter().map(|n| n.map(str::to_string)).collect()
    }

    #[test]
    fn empty_timeline_keeps_current_labels() {
        let segments = [(0.0, 2.0), (2.0, 5.0)];
        assert_eq!(assign_speakers(&segments, &[]), vec![None, None]);
        assert_eq!(
            speaker_label_for(TrackKind::System, "Sistema", None, None),
            "Sistema"
        );
        assert_eq!(
            speaker_label_for(TrackKind::Mic, "Micrófono", None, None),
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
        assert_eq!(assign_speakers(&[(0.0, 1.0)], &[evs(0.0, &[])]), vec![None]);
    }

    #[test]
    fn only_system_segments_take_names() {
        assert_eq!(
            speaker_label_for(TrackKind::System, "Sistema", Some("Laura"), None),
            "Laura"
        );
        assert_eq!(
            speaker_label_for(TrackKind::Mic, "Micrófono", Some("Laura"), None),
            "Micrófono"
        );
    }

    #[test]
    fn the_microphone_takes_your_own_name_when_known() {
        assert_eq!(
            speaker_label_for(TrackKind::Mic, "Micrófono", Some("Laura"), Some("Gus")),
            "Gus"
        );
        assert_eq!(
            speaker_label_for(TrackKind::Mic, "Micrófono", None, Some("  ")),
            "Micrófono"
        );
        // The system track never takes your name.
        assert_eq!(
            speaker_label_for(TrackKind::System, "Sistema", None, Some("Gus")),
            "Sistema"
        );
    }

    #[test]
    fn speaker_sets_win_by_majority_like_single_names() {
        // 0–2 Ana, 2–6 Ana+Luis, 6–7 nobody, 7–∞ Luis+Ana (the same set).
        let timeline = [
            evs(0.0, &["Ana"]),
            evs(2.0, &["Ana", "Luis"]),
            evs(6.0, &[]),
            evs(7.0, &["Luis", " Ana ", "Luis"]),
        ];
        assert_eq!(
            names(assign_speakers(
                &[(0.0, 3.0), (1.0, 5.0), (5.0, 9.0), (1.0, 3.0)],
                &timeline
            )),
            vec![
                Some("Ana".into()),      // 2 s Ana, 1 s Ana+Luis
                Some("Ana+Luis".into()), // 1 s Ana, 3 s the pair
                Some("Ana+Luis".into()), // 1 + 2 s of the pair, in its first order
                Some("Ana".into()),      // tie 1/1: the earlier span
            ]
        );
    }

    #[test]
    fn set_labels_join_names_in_the_interface_language() {
        use crate::i18n::{with_lang, Lang};
        let set = |v: &[&str]| v.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            with_lang(Lang::Es, || speaker_set_label(&set(&["Ana"]))),
            "Ana"
        );
        assert_eq!(
            with_lang(Lang::Es, || speaker_set_label(&set(&[
                "Ana", "Luis", "Marta"
            ]))),
            "Ana, Luis y Marta"
        );
        assert_eq!(
            with_lang(Lang::En, || speaker_set_label(&set(&["Ana", "Luis"]))),
            "Ana and Luis"
        );
    }

    #[test]
    fn speaking_times_count_every_name_of_a_set() {
        let timeline = [
            evs(0.0, &["Ana"]),
            evs(2.0, &["Ana", "Luis"]),
            evs(5.0, &[]),
        ];
        assert_eq!(
            secs(&speaking_times(&timeline, 10.0)),
            vec![("Ana", 5.0), ("Luis", 3.0)]
        );
    }

    #[test]
    fn set_changes_drop_repeats_of_the_same_set() {
        let timeline = [
            evs(3.0, &["Luis", "Ana"]),
            evs(0.0, &["Ana"]),
            evs(2.0, &["Ana", "Luis"]),
            evs(4.0, &[" "]),
            evs(f64::NAN, &["X"]),
        ];
        // 2.0 → {Ana, Luis}; 3.0 is the same set; 4.0 → nobody.
        assert_eq!(set_change_offsets(&timeline), vec![0.0, 2.0, 4.0]);
    }

    fn secs(v: &[(String, f64)]) -> Vec<(&str, f64)> {
        v.iter().map(|(n, s)| (n.as_str(), *s)).collect()
    }

    #[test]
    fn speaking_times_add_up_per_speaker_until_the_end() {
        // 0–4 Ana, 4–6 Bob, 6–7 nobody, 7–10 Ana (last event lasts until `until`).
        let timeline = [
            ev(4.0, Some("Bob")),
            ev(0.0, Some("Ana")),
            ev(6.0, None),
            ev(7.0, Some("Ana ")),
        ];
        assert_eq!(
            secs(&speaking_times(&timeline, 10.0)),
            vec![("Ana", 7.0), ("Bob", 2.0)]
        );
        // Spans past the end of the recording are clipped or dropped.
        assert_eq!(
            secs(&speaking_times(&timeline, 5.0)),
            vec![("Ana", 4.0), ("Bob", 1.0)]
        );
    }

    #[test]
    fn speaking_times_ignore_blank_names_bad_offsets_and_bad_ends() {
        let timeline = [
            ev(0.0, Some("  ")),
            ev(f64::NAN, Some("X")),
            ev(2.0, Some("Bob")),
        ];
        assert_eq!(secs(&speaking_times(&timeline, 3.0)), vec![("Bob", 1.0)]);
        assert!(speaking_times(&timeline, f64::NAN).is_empty());
        assert!(speaking_times(&[], 10.0).is_empty());
        // Ties keep the order of the first word.
        let tie = [ev(0.0, Some("Bob")), ev(1.0, Some("Ana"))];
        assert_eq!(
            secs(&speaking_times(&tie, 2.0)),
            vec![("Bob", 1.0), ("Ana", 1.0)]
        );
    }

    #[test]
    fn card_uses_the_title_and_keeps_the_code_apart() {
        let record = MeetingRecord {
            session_id: "s1".into(),
            meet_code: "abc-defg-hij".into(),
            title: Some("  Weekly sync ".into()),
            started_at_ms: Some(1_000),
            ended_at_ms: Some(3_601_000),
            participants: vec!["Ana".into(), " ".into(), "Bob".into(), "Ana".into()],
            ..Default::default()
        };
        let card = meeting_card(&record, &[("Bob".into(), 90.0), ("Eva".into(), 30.0)]);
        assert_eq!(card.heading, "Weekly sync");
        assert_eq!(card.code.as_deref(), Some("abc-defg-hij"));
        assert_eq!(card.started_at_ms, Some(1_000));
        assert_eq!(card.duration_secs, Some(3_600));
        assert_eq!(
            card.participants,
            vec![
                ParticipantView {
                    name: "Ana".into(),
                    speaking_secs: None
                },
                ParticipantView {
                    name: "Bob".into(),
                    speaking_secs: Some(90)
                },
                // Heard speaking but missing from the list: still a participant.
                ParticipantView {
                    name: "Eva".into(),
                    speaking_secs: Some(30)
                },
            ]
        );
    }

    #[test]
    fn card_without_title_shows_the_code_once_and_no_duration_while_open() {
        let record = MeetingRecord {
            session_id: "s1".into(),
            meet_code: "abc-defg-hij".into(),
            title: Some("   ".into()),
            started_at_ms: Some(5_000),
            ended_at_ms: None,
            ..Default::default()
        };
        let card = meeting_card(&record, &[("Ana".into(), 0.4)]);
        assert_eq!(card.heading, "abc-defg-hij");
        assert_eq!(card.code, None);
        assert_eq!(card.duration_secs, None);
        // Less than a second of speech is not shown as a participant on its own.
        assert!(card.participants.is_empty());
        // An end before the start gives no duration either.
        let backwards = MeetingRecord {
            ended_at_ms: Some(1_000),
            ..record
        };
        assert_eq!(meeting_card(&backwards, &[]).duration_secs, None);
    }

    #[test]
    fn participant_label_adds_the_speaking_time() {
        let quiet = ParticipantView {
            name: "Ana".into(),
            speaking_secs: None,
        };
        assert_eq!(participant_label(&quiet), "Ana");
        let talker = ParticipantView {
            name: "Bob".into(),
            speaking_secs: Some(150),
        };
        assert_eq!(participant_label(&talker), "Bob · 3 min");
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
                self_name: None,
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
        insert_speaker_event(conn, "s1", 2.0, &["Bob".into()]).expect("event");
        insert_speaker_event(conn, "s1", 1.0, &["Ana".into()]).expect("event");
        insert_speaker_event(conn, "s1", -3.0, &[]).expect("event");
        insert_speaker_event(conn, "s1", 3.0, &["Ana".into(), "Bob".into()]).expect("event");
        set_self_name(conn, "s1", "Gus").expect("self");
        let meeting = meeting_of_recording(conn, rid).expect("q").expect("some");
        assert_eq!(meeting.title.as_deref(), Some("Sync"));
        assert_eq!(meeting.started_at_ms, Some(10));
        assert_eq!(meeting.ended_at_ms, Some(500));
        assert_eq!(meeting.participants, vec!["Ana", "Bob"]);
        assert_eq!(meeting.self_name.as_deref(), Some("Gus"));
        assert_eq!(
            timeline_of_recording(conn, rid).expect("timeline"),
            vec![
                ev(0.0, None),
                ev(1.0, Some("Ana")),
                ev(2.0, Some("Bob")),
                evs(3.0, &["Ana", "Bob"])
            ]
        );
        // A later start without a self name keeps the stored one.
        upsert_meeting(
            conn,
            &MeetingRecord {
                session_id: "s1".into(),
                meet_code: "abc-defg-hij".into(),
                ..Default::default()
            },
        )
        .expect("update");
        assert_eq!(
            meeting_of_session(conn, "s1")
                .expect("q")
                .expect("some")
                .self_name
                .as_deref(),
            Some("Gus")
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
        assert!(!insert_speaker_event(conn, "s1", 1.0, &["y".into()]).expect("capped"));
        assert!(insert_speaker_event(conn, "s2", 1.0, &["y".into()]).expect("other session"));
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
        insert_speaker_event(db.conn(), "s1", 1.0, &["Ana".into()]).expect("event");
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

    /// Rows written by 2.2.0 (no `self_name`, no `names_json`) stay readable.
    #[test]
    fn meeting_rows_from_before_speaker_sets_are_migrated_and_readable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let conn = Connection::open(dir.path().join("v220.db")).expect("open");
        conn.execute_batch(
            "CREATE TABLE meeting_sessions (
                session_id TEXT PRIMARY KEY, source TEXT NOT NULL DEFAULT 'google_meet',
                meet_code TEXT NOT NULL, title TEXT, url TEXT, started_at_ms INTEGER,
                ended_at_ms INTEGER, participants TEXT NOT NULL DEFAULT '[]',
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
             CREATE TABLE meeting_speaker_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
                offset_sec REAL NOT NULL, name TEXT);
             INSERT INTO meeting_sessions (session_id, meet_code) VALUES ('old', 'abc-defg-hij');
             INSERT INTO meeting_speaker_events (session_id, offset_sec, name)
                VALUES ('old', 1.0, 'Ana'), ('old', 2.0, NULL);",
        )
        .expect("2.2.0 schema");
        migrate(&conn).expect("migrate");
        migrate(&conn).expect("idempotent");
        let meeting = meeting_of_session(&conn, "old").expect("q").expect("some");
        assert_eq!(meeting.self_name, None);
        assert_eq!(
            speaker_events(&conn, "old").expect("events"),
            vec![ev(1.0, Some("Ana")), ev(2.0, None)]
        );
        // New rows keep the legacy `name` column filled with the first name, so a
        // downgraded app still reads one speaker.
        insert_speaker_event(&conn, "old", 3.0, &["Luis".into(), "Ana".into()]).expect("new");
        let legacy: Option<String> = conn
            .query_row(
                "SELECT name FROM meeting_speaker_events WHERE offset_sec = 3.0",
                [],
                |row| row.get(0),
            )
            .expect("legacy name");
        assert_eq!(legacy.as_deref(), Some("Luis"));
        // A corrupt set falls back to the legacy name.
        conn.execute(
            "UPDATE meeting_speaker_events SET names_json = 'not json' WHERE offset_sec = 1.0",
            [],
        )
        .expect("corrupt");
        assert_eq!(
            speaker_events(&conn, "old").expect("events")[0],
            ev(1.0, Some("Ana"))
        );
    }
}
