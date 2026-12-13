//! Numbered schema migrations for the notebook (spec §8). Each step runs inside one
//! `BEGIN IMMEDIATE` transaction after a consistent copy of the database file
//! (`VACUUM INTO`), and the version lives in `PRAGMA user_version`. Opening an already
//! migrated database only reads that pragma.
//!
//! Older columns of the base tables are still added by `Database::init` (idempotent
//! `ALTER TABLE`), which always runs first.

use std::path::Path;

use rusqlite::{Connection, Result};

/// Schema version written by this build.
pub const SCHEMA_VERSION: i64 = 1;

/// Whether the bundled SQLite has FTS5 (checked by creating a temporary table).
pub fn fts5_available(conn: &Connection) -> bool {
    let probe = conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.scrivano_fts5_probe USING fts5(x);
         DROP TABLE IF EXISTS temp.scrivano_fts5_probe;",
    );
    probe.is_ok()
}

/// `true` when the full-text index exists in this database.
pub fn has_segment_search(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'segment_search'",
        [],
        |_| Ok(()),
    )
    .is_ok()
}

fn user_version(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

/// Brings the database to [`SCHEMA_VERSION`]. `backup_dir` receives a copy of the file
/// before the first step that changes it (`None` skips the copy, e.g. in memory).
pub fn migrate(conn: &Connection, db_path: Option<&Path>) -> Result<()> {
    if user_version(conn)? >= SCHEMA_VERSION {
        return Ok(());
    }
    if let Some(path) = db_path {
        backup_before_migration(conn, path, user_version(conn)?);
    }
    let fts = fts5_available(conn);
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    // Another connection may have migrated while this one waited for the lock.
    let current: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current < 1 {
        migration_1(&tx, fts)?;
    }
    tx.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    tx.commit()
}

/// Copies the database next to itself (`<name>.v<version>.bak`) before migrating. A
/// failed copy is reported and does not stop the migration: the steps are additive.
fn backup_before_migration(conn: &Connection, db_path: &Path, version: i64) {
    let has_data = conn
        .query_row("SELECT COUNT(*) FROM recordings", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap_or(0)
        > 0;
    if !has_data {
        return;
    }
    let Some(name) = db_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
    else {
        return;
    };
    let target = db_path.with_file_name(format!("{name}.v{version}.bak"));
    if target.exists() {
        return;
    }
    let quoted = target.to_string_lossy().replace('\'', "''");
    if let Err(e) = conn.execute_batch(&format!("VACUUM INTO '{quoted}'")) {
        eprintln!("[db] no se pudo copiar la base antes de actualizarla: {e}");
    }
}

/// Adds `column` to `table` unless it already exists.
fn add_column(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<()> {
    let exists = conn
        .prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>>>()?
        .iter()
        .any(|c| c == column);
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}

/// Wave 6: jobs, artifacts with versions, human task state, voices, title source,
/// transcript revision, AI-corrected segment layer and the FTS5 segment index.
fn migration_1(conn: &Connection, fts: bool) -> Result<()> {
    add_column(conn, "recordings", "title_source", "TEXT")?;
    add_column(
        conn,
        "recordings",
        "transcript_revision",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(conn, "transcript_segments", "corrected_text", "TEXT")?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_segments_recording
            ON transcript_segments(recording_id, start_sec);
         CREATE TABLE IF NOT EXISTS jobs (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            recording_id  INTEGER NOT NULL,
            stage         TEXT NOT NULL,
            kind          TEXT,
            input_hash    TEXT NOT NULL,
            version       INTEGER NOT NULL,
            status        TEXT NOT NULL DEFAULT 'queued',
            progress      INTEGER NOT NULL DEFAULT 0,
            attempts      INTEGER NOT NULL DEFAULT 0,
            error         TEXT,
            recoverable   INTEGER NOT NULL DEFAULT 1,
            created_at    TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at    TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(recording_id, stage, input_hash)
         );
         CREATE INDEX IF NOT EXISTS idx_jobs_status ON jobs(status, id);
         CREATE TABLE IF NOT EXISTS artifacts (
            id                  INTEGER PRIMARY KEY AUTOINCREMENT,
            recording_id        INTEGER,
            project             TEXT,
            revision            INTEGER NOT NULL,
            kind                TEXT NOT NULL,
            json                TEXT NOT NULL,
            valid               INTEGER NOT NULL DEFAULT 1,
            error               TEXT,
            warnings            TEXT,
            model               TEXT NOT NULL,
            template_version    INTEGER NOT NULL,
            transcript_revision INTEGER NOT NULL,
            stale               INTEGER NOT NULL DEFAULT 0,
            job_id              INTEGER,
            created_at          TEXT NOT NULL DEFAULT (datetime('now', 'localtime'))
         );
         CREATE INDEX IF NOT EXISTS idx_artifacts_recording
            ON artifacts(recording_id, kind, revision);
         CREATE TABLE IF NOT EXISTS actions (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            recording_id  INTEGER NOT NULL,
            artifact_id   INTEGER NOT NULL,
            item_index    INTEGER NOT NULL,
            title         TEXT NOT NULL,
            owner         TEXT,
            due_text      TEXT,
            due_date      TEXT,
            status        TEXT NOT NULL DEFAULT 'sugerida',
            segment_ids   TEXT NOT NULL,
            quote         TEXT NOT NULL,
            updated_at    TEXT NOT NULL DEFAULT (datetime('now', 'localtime')),
            UNIQUE(artifact_id, item_index)
         );
         CREATE INDEX IF NOT EXISTS idx_actions_recording ON actions(recording_id);
         CREATE TABLE IF NOT EXISTS recording_voices (
            recording_id  INTEGER NOT NULL,
            voice_key     TEXT NOT NULL,
            display_name  TEXT NOT NULL,
            PRIMARY KEY (recording_id, voice_key)
         );",
    )?;
    if fts {
        create_segment_search(conn)?;
    }
    Ok(())
}

/// The FTS5 index of the current text of every segment of recordings outside the trash
/// (rowid = segment id), kept up to date by triggers in the same transaction as the
/// change, and filled once from the existing segments.
fn create_segment_search(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS segment_search USING fts5(
            meeting_id UNINDEXED, body, tokenize='unicode61 remove_diacritics 2'
         );
         CREATE TRIGGER IF NOT EXISTS segment_search_insert
         AFTER INSERT ON transcript_segments
         WHEN (SELECT deleted_at FROM recordings WHERE id = new.recording_id) IS NULL
         BEGIN
            INSERT INTO segment_search(rowid, meeting_id, body)
            VALUES (new.id, new.recording_id,
                    COALESCE(new.edited_text, new.corrected_text, new.text));
         END;
         CREATE TRIGGER IF NOT EXISTS segment_search_delete
         AFTER DELETE ON transcript_segments
         BEGIN
            DELETE FROM segment_search WHERE rowid = old.id;
         END;
         CREATE TRIGGER IF NOT EXISTS segment_search_update
         AFTER UPDATE OF text, edited_text, corrected_text, recording_id
         ON transcript_segments
         BEGIN
            DELETE FROM segment_search WHERE rowid = old.id;
            INSERT INTO segment_search(rowid, meeting_id, body)
            SELECT new.id, new.recording_id,
                   COALESCE(new.edited_text, new.corrected_text, new.text)
            WHERE (SELECT deleted_at FROM recordings WHERE id = new.recording_id) IS NULL;
         END;
         CREATE TRIGGER IF NOT EXISTS segment_search_trash
         AFTER UPDATE OF deleted_at ON recordings
         WHEN new.deleted_at IS NOT NULL AND old.deleted_at IS NULL
         BEGIN
            DELETE FROM segment_search WHERE rowid IN
                (SELECT id FROM transcript_segments WHERE recording_id = new.id);
         END;
         CREATE TRIGGER IF NOT EXISTS segment_search_restore
         AFTER UPDATE OF deleted_at ON recordings
         WHEN new.deleted_at IS NULL AND old.deleted_at IS NOT NULL
         BEGIN
            INSERT INTO segment_search(rowid, meeting_id, body)
            SELECT id, recording_id, COALESCE(edited_text, corrected_text, text)
            FROM transcript_segments WHERE recording_id = new.id;
         END;
         DELETE FROM segment_search;
         INSERT INTO segment_search(rowid, meeting_id, body)
         SELECT s.id, s.recording_id, COALESCE(s.edited_text, s.corrected_text, s.text)
         FROM transcript_segments s JOIN recordings r ON r.id = s.recording_id
         WHERE r.deleted_at IS NULL;",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Database, NewRecording};

    /// The schema exactly as wave 5 left it (what users have on disk today).
    fn wave5_schema(conn: &Connection) {
        conn.execute_batch(
            "CREATE TABLE recordings (
                id INTEGER PRIMARY KEY AUTOINCREMENT, filename TEXT NOT NULL,
                filepath TEXT NOT NULL, created_at TEXT NOT NULL,
                duration_secs REAL NOT NULL DEFAULT 0.0,
                ollama_used INTEGER NOT NULL DEFAULT 0, ollama_model TEXT, title TEXT,
                tags TEXT, meeting_id TEXT, source_app TEXT, sample_rate INTEGER,
                channels INTEGER, language TEXT, has_transcript INTEGER NOT NULL DEFAULT 0,
                has_summaries INTEGER NOT NULL DEFAULT 0,
                is_favorite INTEGER NOT NULL DEFAULT 0, category TEXT, deleted_at TEXT);
             CREATE TABLE transcript_segments (
                id INTEGER PRIMARY KEY AUTOINCREMENT, recording_id INTEGER NOT NULL,
                start_sec REAL NOT NULL, end_sec REAL NOT NULL, text TEXT NOT NULL,
                speaker_label TEXT, edited_text TEXT, track TEXT);
             INSERT INTO recordings (filename, filepath, created_at, title)
                VALUES ('a.txt', '/r/a.txt', '2026-10-20 10:00:00', 'Planificación');
             INSERT INTO recordings (filename, filepath, created_at, deleted_at)
                VALUES ('b.txt', '/r/b.txt', '2026-10-21 10:00:00', '2026-10-22 10:00:00');
             INSERT INTO transcript_segments (recording_id, start_sec, end_sec, text, edited_text)
                VALUES (1, 0.0, 2.0, 'Publicamos la versión el viernes', NULL),
                       (1, 2.0, 4.0, 'texto original', 'Laura prepara la etiqueta'),
                       (2, 0.0, 1.0, 'reunión en la papelera', NULL);",
        )
        .expect("wave 5 schema");
    }

    fn search_ids(db: &Database, query: &str) -> Vec<i64> {
        db.conn()
            .prepare(
                "SELECT rowid FROM segment_search WHERE segment_search MATCH ?1 ORDER BY rowid",
            )
            .expect("prepare")
            .query_map([query], |row| row.get(0))
            .expect("query")
            .collect::<Result<Vec<i64>>>()
            .expect("rows")
    }

    #[test]
    fn bundled_sqlite_has_fts5() {
        let conn = Connection::open_in_memory().expect("memory");
        assert!(fts5_available(&conn));
    }

    #[test]
    fn migrating_the_wave5_schema_backfills_the_index_and_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("recordings.db");
        wave5_schema(&Connection::open(&path).expect("raw"));
        for _ in 0..3 {
            let db = Database::open(&path).expect("migrates");
            let version: i64 = db
                .conn()
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .expect("version");
            assert_eq!(version, SCHEMA_VERSION);
        }
        let db = Database::open(&path).expect("open");
        // Accent-insensitive, edits indexed, trash excluded.
        assert_eq!(search_ids(&db, "version"), vec![1]);
        assert_eq!(search_ids(&db, "etiqueta"), vec![2]);
        assert!(
            search_ids(&db, "original").is_empty(),
            "the edit replaces the text"
        );
        assert!(
            search_ids(&db, "papelera").is_empty(),
            "trash is not indexed"
        );
        // A copy was made before changing a database with data.
        assert!(dir.path().join("recordings.db.v0.bak").exists());
        let entries = db.list_recordings().expect("legacy rows still readable");
        assert_eq!(entries[0].title.as_deref(), Some("Planificación"));
    }

    #[test]
    fn index_follows_inserts_edits_deletes_trash_and_restore() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        let id = db
            .insert_recording(NewRecording {
                filename: "x.txt",
                filepath: "/r/x.txt",
                created_at: "2026-10-20 10:00:00",
                duration_secs: 10.0,
                ollama_used: false,
                ollama_model: None,
                title: None,
                tags: None,
            })
            .expect("recording");
        let seg = db
            .insert_segment(id, 0.0, 1.0, "presupuesto anual")
            .expect("seg");
        assert_eq!(search_ids(&db, "presupuesto"), vec![seg]);
        db.update_segment_text(seg, Some("calendario de lanzamiento"))
            .expect("edit");
        assert!(search_ids(&db, "presupuesto").is_empty());
        assert_eq!(search_ids(&db, "lanzamiento"), vec![seg]);
        db.move_to_trash(&[id]).expect("trash");
        assert!(search_ids(&db, "lanzamiento").is_empty());
        db.restore_from_trash(&[id]).expect("restore");
        assert_eq!(search_ids(&db, "lanzamiento"), vec![seg]);
        db.delete_permanently(id).expect("delete");
        assert!(search_ids(&db, "lanzamiento").is_empty());
    }
}
