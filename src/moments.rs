//! Marked moments of a recording: bookmarks the person adds while recording ("Marcar"
//! in the recorder, the tray menu, the keyboard shortcut, or the "Mark" control the
//! browser extension shows inside Google Meet), each with an optional kind (decision,
//! task, important) and a short label.
//!
//! `recording_moments` follows the pattern of `recording_events`: a moment is written
//! with its capture `session_id` (a Meet mark arrives while the recording runs, before
//! the recording row exists) and gets its `recording_id` when the session is saved
//! ([`link_session`]). Marks made in the app are engine markers turned into moments when
//! the recording is saved. Markers saved by older versions in `highlights` are copied
//! once by [`migrate`] (`legacy_highlight_id`), so every moment lives in one table.
//!
//! Nothing here is required to record or transcribe: Scrivano works the same without
//! moments and without the extension.

use rusqlite::{params, Connection, Result};

pub use scrivano_bridge_protocol::MomentKind;

/// Longest label of a moment (characters).
pub const MAX_LABEL_CHARS: usize = 120;

/// Moments kept per capture session (far more than any real meeting needs).
pub const MAX_MOMENTS_PER_SESSION: i64 = 500;

/// Where a moment was marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MomentSource {
    /// In Scrivano (recorder button, tray menu or keyboard shortcut).
    App,
    /// In Google Meet, through the browser extension.
    Meet,
}

impl MomentSource {
    pub fn key(self) -> &'static str {
        match self {
            MomentSource::App => "app",
            MomentSource::Meet => "meet",
        }
    }

    /// Unknown keys read as [`MomentSource::App`].
    pub fn from_key(key: &str) -> Self {
        match key {
            "meet" => MomentSource::Meet,
            _ => MomentSource::App,
        }
    }
}

/// One marked moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    pub id: i64,
    /// Useful seconds from the start of the recording (pauses excluded), the time base
    /// of the transcript.
    pub offset_sec: f64,
    pub kind: MomentKind,
    pub label: Option<String>,
    pub source: MomentSource,
    /// When it was stored (SQLite `CURRENT_TIMESTAMP`, UTC).
    pub created_at: String,
}

/// Creates the table and copies legacy `highlights` once (idempotent; called from
/// `Database::init` after the `highlights` table exists).
pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS recording_moments (
            id                  INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id          TEXT,
            recording_id        INTEGER,
            offset_sec          REAL NOT NULL,
            kind                TEXT NOT NULL DEFAULT 'none',
            label               TEXT,
            source              TEXT NOT NULL DEFAULT 'app',
            created_at          TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            legacy_highlight_id INTEGER UNIQUE
        );
        CREATE INDEX IF NOT EXISTS idx_recording_moments_session
            ON recording_moments(session_id);
        CREATE INDEX IF NOT EXISTS idx_recording_moments_recording
            ON recording_moments(recording_id, offset_sec);",
    )?;
    let highlights: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'highlights')",
        [],
        |row| row.get(0),
    )?;
    if highlights {
        conn.execute(
            "INSERT OR IGNORE INTO recording_moments
                (recording_id, offset_sec, kind, label, source, legacy_highlight_id)
             SELECT recording_id, timestamp_sec, 'none', label, 'app', id FROM highlights",
            [],
        )?;
    }
    Ok(())
}

/// A label as stored: control characters become spaces, runs of whitespace collapse,
/// at most [`MAX_LABEL_CHARS`] characters; blank gives `None`.
pub fn clean_label(raw: &str) -> Option<String> {
    let text = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cut: String = text.chars().take(MAX_LABEL_CHARS).collect();
    let cut = cut.trim().to_string();
    (!cut.is_empty()).then_some(cut)
}

fn finite_offset(offset_sec: f64) -> f64 {
    if offset_sec.is_finite() {
        offset_sec.max(0.0)
    } else {
        0.0
    }
}

/// Stores a moment of a running capture session. Returns `false` (nothing stored) once
/// the session has [`MAX_MOMENTS_PER_SESSION`] moments.
pub fn insert_for_session(
    conn: &Connection,
    session_id: &str,
    offset_sec: f64,
    kind: MomentKind,
    source: MomentSource,
) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM recording_moments WHERE session_id = ?1",
        params![session_id],
        |row| row.get(0),
    )?;
    if count >= MAX_MOMENTS_PER_SESSION {
        return Ok(false);
    }
    conn.execute(
        "INSERT INTO recording_moments (session_id, offset_sec, kind, source)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            session_id,
            finite_offset(offset_sec),
            kind.key(),
            source.key()
        ],
    )?;
    Ok(true)
}

/// Stores a moment of a saved recording (the markers of a capture, when it is saved).
pub fn insert_for_recording(
    conn: &Connection,
    recording_id: i64,
    session_id: Option<&str>,
    offset_sec: f64,
    kind: MomentKind,
    label: Option<&str>,
    source: MomentSource,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO recording_moments (session_id, recording_id, offset_sec, kind, label, source)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            session_id,
            recording_id,
            finite_offset(offset_sec),
            kind.key(),
            label.and_then(clean_label),
            source.key()
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Gives the moments of a saved session their recording.
pub fn link_session(conn: &Connection, session_id: &str, recording_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE recording_moments SET recording_id = ?1 WHERE session_id = ?2",
        params![recording_id, session_id],
    )?;
    Ok(())
}

/// Moments of a recording in time order (also those of its capture sessions that were
/// not linked yet).
pub fn of_recording(conn: &Connection, recording_id: i64) -> Result<Vec<Moment>> {
    let mut stmt = conn.prepare(
        "SELECT id, offset_sec, kind, label, source, created_at FROM recording_moments
         WHERE recording_id = ?1
            OR session_id IN (SELECT session_id FROM recording_sessions WHERE recording_id = ?1)
         ORDER BY offset_sec, id",
    )?;
    let rows = stmt.query_map(params![recording_id], |row| {
        let kind: String = row.get(2)?;
        let source: String = row.get(4)?;
        Ok(Moment {
            id: row.get(0)?,
            offset_sec: row.get(1)?,
            kind: MomentKind::from_key(&kind).unwrap_or_default(),
            label: row.get(3)?,
            source: MomentSource::from_key(&source),
            created_at: row.get(5)?,
        })
    })?;
    rows.collect()
}

/// Changes the kind of a moment.
pub fn set_kind(conn: &Connection, id: i64, kind: MomentKind) -> Result<()> {
    conn.execute(
        "UPDATE recording_moments SET kind = ?1 WHERE id = ?2",
        params![kind.key(), id],
    )?;
    Ok(())
}

/// Deletes one moment (and the legacy highlight it came from, so [`migrate`] does not
/// copy it back).
pub fn delete(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM highlights WHERE id =
            (SELECT legacy_highlight_id FROM recording_moments WHERE id = ?1)",
        params![id],
    )?;
    conn.execute("DELETE FROM recording_moments WHERE id = ?1", params![id])?;
    Ok(())
}

/// Deletes the moments of a discarded capture session.
pub fn delete_session(conn: &Connection, session_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM recording_moments WHERE session_id = ?1",
        params![session_id],
    )?;
    Ok(())
}

/// Deletes every moment of a recording (permanent delete).
pub fn delete_for_recording(conn: &Connection, recording_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM recording_moments WHERE recording_id = ?1
            OR session_id IN (SELECT session_id FROM recording_sessions WHERE recording_id = ?1)",
        params![recording_id],
    )?;
    Ok(())
}

// ── Text (pure) ──────────────────────────────────────────────────────────────

/// Name of a kind in the interface language.
pub fn kind_label(kind: MomentKind) -> &'static str {
    match kind {
        MomentKind::None => crate::tr!(es: "Momento", en: "Moment"),
        MomentKind::Decision => crate::tr!(es: "Decisión", en: "Decision"),
        MomentKind::Task => crate::tr!(es: "Tarea", en: "Task"),
        MomentKind::Important => crate::tr!(es: "Importante", en: "Important"),
    }
}

/// "10:14 · Decisión · label" (interface language).
pub fn moment_line(moment: &Moment) -> String {
    let mut parts = vec![
        crate::transcript_view::format_offset(moment.offset_sec),
        kind_label(moment.kind).to_string(),
    ];
    if let Some(label) = moment.label.as_deref().filter(|l| !l.trim().is_empty()) {
        parts.push(label.trim().to_string());
    }
    parts.join(" · ")
}

/// Who marked it, for the tooltip of a moment.
pub fn source_label(source: MomentSource) -> &'static str {
    match source {
        MomentSource::App => crate::tr!(es: "Marcado en Scrivano", en: "Marked in Scrivano"),
        MomentSource::Meet => crate::tr!(es: "Marcado en Google Meet", en: "Marked in Google Meet"),
    }
}

/// The moment as the AI model reads it next to the transcript, e.g.
/// "[10:14 · decisión] marcado por la persona: «precio»". Spanish, like the prompts.
pub fn ai_note(moment: &Moment) -> String {
    // i18n-ignore: AI prompt data (Spanish, like every prompt)
    let kind = match moment.kind {
        MomentKind::None => None,
        MomentKind::Decision => Some("decisión"), // i18n-ignore
        MomentKind::Task => Some("tarea"),        // i18n-ignore
        MomentKind::Important => Some("importante"),
    };
    let time = crate::transcript_view::format_offset(moment.offset_sec);
    let head = match kind {
        Some(kind) => format!("[{time} · {kind}]"),
        None => format!("[{time}]"),
    };
    let mut note = format!("{head} marcado por la persona"); // i18n-ignore
    if let Some(label) = moment.label.as_deref().and_then(clean_label) {
        note.push_str(&format!(": «{label}»"));
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Database, NewRecording};

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("dir");
        let db = Database::open(&dir.path().join("t.db")).expect("db");
        (dir, db)
    }

    fn recording(db: &Database, name: &str) -> i64 {
        db.insert_recording(NewRecording {
            filename: name,
            filepath: &format!("/r/{name}.txt"),
            created_at: "2026-12-16 10:00:00",
            duration_secs: 60.0,
            ollama_used: false,
            ollama_model: None,
            title: None,
            tags: None,
        })
        .expect("recording")
    }

    fn moment(offset_sec: f64, kind: MomentKind, label: Option<&str>) -> Moment {
        Moment {
            id: 1,
            offset_sec,
            kind,
            label: label.map(str::to_string),
            source: MomentSource::App,
            created_at: String::new(),
        }
    }

    #[test]
    fn kinds_and_sources_have_stable_keys() {
        for kind in MomentKind::ALL {
            assert_eq!(MomentKind::from_key(kind.key()), Some(kind));
        }
        assert_eq!(MomentKind::from_key("urgent"), None);
        for source in [MomentSource::App, MomentSource::Meet] {
            assert_eq!(MomentSource::from_key(source.key()), source);
        }
        assert_eq!(MomentSource::from_key("?"), MomentSource::App);
    }

    #[test]
    fn labels_are_cleaned_and_bounded() {
        assert_eq!(clean_label("  "), None);
        assert_eq!(clean_label(" a\n\tb  c "), Some("a b c".into()));
        let long = "x".repeat(MAX_LABEL_CHARS + 10);
        assert_eq!(
            clean_label(&long).map(|l| l.chars().count()),
            Some(MAX_LABEL_CHARS)
        );
    }

    #[test]
    fn migration_is_idempotent_and_copies_legacy_highlights_once() {
        let (_dir, db) = db();
        let id = recording(&db, "a");
        db.insert_highlight(id, 12.5, Some("precio")).expect("h");
        // Database::open already ran it once (before the highlight existed): run again.
        migrate(db.conn()).expect("again");
        migrate(db.conn()).expect("and again");
        let moments = of_recording(db.conn(), id).expect("moments");
        assert_eq!(moments.len(), 1);
        assert_eq!(moments[0].offset_sec, 12.5);
        assert_eq!(moments[0].kind, MomentKind::None);
        assert_eq!(moments[0].label.as_deref(), Some("precio"));
        assert_eq!(moments[0].source, MomentSource::App);
        // Deleting it deletes the highlight too: it never comes back.
        delete(db.conn(), moments[0].id).expect("delete");
        migrate(db.conn()).expect("migrate");
        assert!(of_recording(db.conn(), id).expect("moments").is_empty());
        assert!(db.get_highlights_by_recording(id).expect("h").is_empty());
    }

    #[test]
    fn migration_upgrades_an_old_database_with_or_without_highlights() {
        let dir = tempfile::tempdir().expect("dir");
        let old = Connection::open(dir.path().join("old.db")).expect("open");
        old.execute_batch(
            "CREATE TABLE highlights (id INTEGER PRIMARY KEY AUTOINCREMENT,
                recording_id INTEGER NOT NULL, timestamp_sec REAL NOT NULL, label TEXT);
             INSERT INTO highlights (recording_id, timestamp_sec, label) VALUES (4, 2.0, NULL);
             INSERT INTO highlights (recording_id, timestamp_sec, label) VALUES (4, 9.0, 'x');",
        )
        .expect("old schema");
        migrate(&old).expect("migrate");
        migrate(&old).expect("idempotent");
        let rows: Vec<(i64, f64, String, String)> = old
            .prepare(
                "SELECT recording_id, offset_sec, kind, source FROM recording_moments ORDER BY id",
            )
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .expect("query")
            .collect::<Result<_>>()
            .expect("rows");
        assert_eq!(
            rows,
            vec![
                (4, 2.0, "none".into(), "app".into()),
                (4, 9.0, "none".into(), "app".into())
            ]
        );
        let bare = Connection::open(dir.path().join("bare.db")).expect("open");
        migrate(&bare).expect("no highlights table");
        migrate(&bare).expect("idempotent");
    }

    #[test]
    fn session_moments_reach_the_recording_when_saved_and_go_with_it() {
        let (_dir, db) = db();
        let id = recording(&db, "a");
        let other = recording(&db, "b");
        db.insert_recording_session("s1", "/r/s1").expect("session");
        assert!(
            insert_for_session(db.conn(), "s1", 30.0, MomentKind::Task, MomentSource::Meet)
                .expect("insert")
        );
        insert_for_session(
            db.conn(),
            "s1",
            f64::NAN,
            MomentKind::None,
            MomentSource::Meet,
        )
        .expect("insert");
        insert_for_recording(
            db.conn(),
            other,
            None,
            1.0,
            MomentKind::None,
            None,
            MomentSource::App,
        )
        .expect("other");
        assert!(of_recording(db.conn(), id).expect("moments").is_empty());
        db.link_session_to_recording("s1", id).expect("link");
        insert_for_recording(
            db.conn(),
            id,
            Some("s1"),
            10.0,
            MomentKind::None,
            Some("  idea \n"),
            MomentSource::App,
        )
        .expect("app mark");
        let moments = of_recording(db.conn(), id).expect("moments");
        let got: Vec<(f64, MomentKind, MomentSource, Option<&str>)> = moments
            .iter()
            .map(|m| (m.offset_sec, m.kind, m.source, m.label.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                (0.0, MomentKind::None, MomentSource::Meet, None),
                (10.0, MomentKind::None, MomentSource::App, Some("idea")),
                (30.0, MomentKind::Task, MomentSource::Meet, None),
            ]
        );
        assert!(!moments[0].created_at.is_empty());
        set_kind(db.conn(), moments[1].id, MomentKind::Decision).expect("kind");
        assert_eq!(
            of_recording(db.conn(), id).expect("moments")[1].kind,
            MomentKind::Decision
        );
        // A permanent delete takes the moments; other recordings keep theirs.
        db.delete_permanently(id).expect("delete");
        let left: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM recording_moments", [], |r| r.get(0))
            .expect("count");
        assert_eq!(left, 1);
        assert_eq!(of_recording(db.conn(), other).expect("other").len(), 1);
    }

    #[test]
    fn a_discarded_session_loses_its_moments_and_sessions_are_capped() {
        let (_dir, db) = db();
        for _ in 0..MAX_MOMENTS_PER_SESSION {
            insert_for_session(db.conn(), "s", 1.0, MomentKind::None, MomentSource::Meet)
                .expect("insert");
        }
        assert!(
            !insert_for_session(db.conn(), "s", 1.0, MomentKind::None, MomentSource::Meet)
                .expect("full")
        );
        insert_for_session(db.conn(), "keep", 1.0, MomentKind::None, MomentSource::Meet)
            .expect("insert");
        delete_session(db.conn(), "s").expect("delete");
        let left: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM recording_moments", [], |r| r.get(0))
            .expect("count");
        assert_eq!(left, 1);
    }

    #[test]
    fn lines_and_ai_notes() {
        use crate::i18n::{with_lang, Lang};
        let m = moment(614.0, MomentKind::Decision, Some(" precio "));
        assert_eq!(
            with_lang(Lang::Es, || moment_line(&m)),
            "10:14 · Decisión · precio"
        );
        assert_eq!(
            with_lang(Lang::En, || moment_line(&moment(
                5.0,
                MomentKind::None,
                None
            ))),
            "00:05 · Moment"
        );
        // The AI note does not depend on the interface language.
        let note = "[10:14 · decisión] marcado por la persona: «precio»";
        assert_eq!(with_lang(Lang::En, || ai_note(&m)), note);
        assert_eq!(with_lang(Lang::Es, || ai_note(&m)), note);
        assert_eq!(
            ai_note(&moment(5.0, MomentKind::None, None)),
            "[00:05] marcado por la persona"
        );
        assert_eq!(
            ai_note(&moment(65.0, MomentKind::Important, Some("\n"))),
            "[01:05 · importante] marcado por la persona"
        );
    }
}
