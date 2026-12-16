use rusqlite::{params, params_from_iter, Connection, Result, Row};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct RecordingEntry {
    pub id: i64,
    pub filename: String,
    pub filepath: String,
    pub created_at: String,
    pub duration_secs: f64,
    pub ollama_used: bool,
    pub ollama_model: Option<String>,
    pub title: Option<String>,
    pub tags: Option<String>,
    pub meeting_id: Option<String>,
    pub source_app: Option<String>,
    pub sample_rate: Option<i32>,
    pub channels: Option<i32>,
    pub language: Option<String>,
    pub has_transcript: bool,
    pub has_summaries: bool,
    pub is_favorite: bool,
    pub category: Option<String>,
    /// Local time (`%Y-%m-%d %H:%M:%S`) when the recording was sent to the trash.
    /// `None` for recordings in the library.
    pub deleted_at: Option<String>,
    /// `user` when the person typed or changed the title (never overwritten by the
    /// AI), `auto` for generated or default titles, `None` for older recordings.
    pub title_source: Option<String>,
    /// Bumped whenever the transcript text or its voices change (staleness of AI
    /// results).
    pub transcript_revision: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct NewRecording<'a> {
    pub filename: &'a str,
    pub filepath: &'a str,
    pub created_at: &'a str,
    pub duration_secs: f64,
    pub ollama_used: bool,
    pub ollama_model: Option<&'a str>,
    pub title: Option<&'a str>,
    pub tags: Option<&'a str>,
}

impl RecordingEntry {
    pub fn duration_display(&self) -> String {
        let total = self.duration_secs as u64;
        let h = total / 3600;
        let m = (total % 3600) / 60;
        let s = total % 60;
        if h > 0 {
            format!("{:02}:{:02}:{:02}", h, m, s)
        } else {
            format!("{:02}:{:02}", m, s)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptSegment {
    pub id: i64,
    pub recording_id: i64,
    pub start_sec: f64,
    pub end_sec: f64,
    /// Text produced by Whisper. Never overwritten.
    pub text: String,
    pub speaker_label: Option<String>,
    /// User correction of `text`, if any. Restoring the original clears it.
    pub edited_text: Option<String>,
    /// Track the segment was transcribed from (`mic` / `system`); `None` for recordings
    /// made before dual-track capture.
    pub track: Option<String>,
    /// Text corrected by the local AI (punctuation, obvious typos). Below the user's
    /// edit and above the Whisper text.
    pub corrected_text: Option<String>,
}

impl TranscriptSegment {
    /// Text shown to the user: the user's edit, else the AI correction, else Whisper's.
    pub fn display_text(&self) -> &str {
        self.edited_text
            .as_deref()
            .or(self.corrected_text.as_deref())
            .unwrap_or(&self.text)
    }

    /// `true` when the AI correction is what is shown.
    pub fn is_ai_corrected(&self) -> bool {
        self.edited_text.is_none() && self.corrected_text.is_some()
    }

    /// `true` when the user changed the original text.
    pub fn is_edited(&self) -> bool {
        self.edited_text.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct Highlight {
    pub id: i64,
    pub recording_id: i64,
    pub timestamp_sec: f64,
    pub label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Summary {
    pub id: i64,
    pub recording_id: i64,
    pub template: String,
    pub content: String,
    pub model_name: Option<String>,
    pub is_thinking_model: bool,
    pub raw_thinking: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UserSettings {
    pub id: i64,
    pub language_default: String,
    pub hotkey_start_stop: String,
    pub hotkey_highlight: String,
    pub audio_input_device: Option<String>,
    pub whisper_model_path: String,
    pub whisper_use_gpu: bool,
    pub ollama_host: String,
    pub ollama_port: i64,
    pub use_ollama_for_stt: bool,
    pub summary_model: String,
    pub summary_stream_mode: String,
    pub summary_thinking_policy: String,
    pub custom_prompt_executive: Option<String>,
    pub custom_prompt_tasks: Option<String>,
    pub custom_prompt_decisions: Option<String>,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            id: 1,
            language_default: "es".to_string(),
            hotkey_start_stop: "Ctrl+Shift+R".to_string(),
            hotkey_highlight: "Ctrl+Shift+H".to_string(),
            audio_input_device: None,
            whisper_model_path: "models/ggml-medium-q5_0.bin".to_string(),
            whisper_use_gpu: true,
            ollama_host: "localhost".to_string(),
            ollama_port: 11434,
            use_ollama_for_stt: false,
            summary_model: "llama3.2".to_string(),
            summary_stream_mode: "auto".to_string(),
            summary_thinking_policy: "hide_thinking".to_string(),
            custom_prompt_executive: None,
            custom_prompt_tasks: None,
            custom_prompt_decisions: None,
        }
    }
}

pub struct Database {
    conn: Connection,
}

/// Columns of `transcript_segments` read into [`TranscriptSegment`] (in order).
pub const SEGMENT_COLUMNS: &str =
    "id, recording_id, start_sec, end_sec, text, speaker_label, edited_text, track, corrected_text";

/// Reads a row selected with [`SEGMENT_COLUMNS`].
pub fn segment_from_row(row: &Row<'_>) -> Result<TranscriptSegment> {
    Ok(TranscriptSegment {
        id: row.get(0)?,
        recording_id: row.get(1)?,
        start_sec: row.get(2)?,
        end_sec: row.get(3)?,
        text: row.get(4)?,
        speaker_label: row.get(5)?,
        edited_text: row.get(6)?,
        track: row.get(7)?,
        corrected_text: row.get(8)?,
    })
}

/// One stored WAV part of a capture track (`track_parts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackPartRow {
    pub session_id: String,
    /// `mic` or `system`.
    pub track: String,
    pub part_index: i64,
    pub path: String,
    /// Timeline position of the first sample.
    pub start_sample: i64,
    pub length: i64,
    pub sample_rate: i64,
    /// `complete` or `recovered`.
    pub status: String,
    pub hash: Option<String>,
    pub recording_id: Option<i64>,
}

/// Something that happened during a capture (`recording_events`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingEventRow {
    pub id: i64,
    pub session_id: String,
    pub recording_id: Option<i64>,
    /// Useful-timeline position in samples at `sample_rate`.
    pub position_samples: i64,
    pub sample_rate: i64,
    pub wall_time: String,
    /// `marker`, `pause`, `resume`, `gap`, `discontinuity` or `device_change`.
    pub kind: String,
    pub track: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RecordingSessionRow {
    pub id: i64,
    pub session_id: String,
    pub session_dir: String,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct RecordingChunkRow {
    pub id: i64,
    pub session_id: String,
    pub chunk_index: i64,
    pub chunk_path: String,
    pub status: String,
}

impl Database {
    pub fn open(db_path: &PathBuf) -> Result<Self> {
        let conn = Connection::open(db_path)?;
        // SQLite disables foreign keys by default and the setting is per connection.
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        // Capture writers register parts from their own threads: wait instead of failing.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let db = Database { conn };
        db.init()?;
        crate::notebook::schema::migrate(&db.conn, Some(db_path.as_path()))?;
        if let Some(env) = crate::snap_paths::SnapEnv::from_env() {
            // Never block opening the library: a failed rebase is retried next time and
            // reads still fall back to the rebased file (see `resolve_entry_path`).
            match db.rebase_snap_paths(&env) {
                Ok(0) => {}
                Ok(n) => eprintln!("[db] {n} rutas actualizadas a la revisión actual del snap"),
                Err(e) => eprintln!("[db] No se pudieron actualizar las rutas del snap: {e}"),
            }
        }
        Ok(db)
    }

    /// Rewrites every stored absolute path that points into an older revision folder of
    /// the snap (`~/snap/<name>/<rev>/…`) to the current `$SNAP_USER_DATA` (see
    /// [`crate::snap_paths`]), in one transaction. A path is rewritten when its rebased
    /// file exists or the stored one does not (so a still-present old file is never
    /// abandoned). Idempotent. Returns the number of values changed.
    ///
    /// # Errors
    /// Any SQLite error; the transaction is then rolled back.
    pub fn rebase_snap_paths(&self, env: &crate::snap_paths::SnapEnv) -> Result<usize> {
        let base = env.snap_dir().to_string_lossy().into_owned();
        let pattern = format!("{}/%", escape_like(&base));
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = 0;
        for (table, column) in STORED_PATH_COLUMNS {
            let rows: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(&format!(
                    "SELECT rowid, {column} FROM {table} WHERE {column} LIKE ?1 ESCAPE '\\'"
                ))?;
                let rows = stmt.query_map(params![pattern], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<Result<_>>()?
            };
            for (rowid, old) in rows {
                let Some(new) = crate::snap_paths::rebased_str(&old, env) else {
                    continue;
                };
                if Path::new(&new).exists() || !Path::new(&old).exists() {
                    tx.execute(
                        &format!("UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"),
                        params![new, rowid],
                    )?;
                    changed += 1;
                }
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// The underlying connection, for the notebook modules (jobs, artifacts, search).
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Consistent copy of the library at `dest` while it is in use (`VACUUM INTO`), then
    /// checked by opening the copy (`integrity_check` and the number of recordings).
    /// Never overwrites: fails if `dest` exists. Audio files are not included. Returns
    /// the number of recordings in the copy.
    ///
    /// # Errors
    /// `dest` exists, the copy fails, or the copy does not verify (it is then removed).
    pub fn backup_to(&self, dest: &std::path::Path) -> anyhow::Result<usize> {
        if dest.exists() {
            anyhow::bail!(crate::tr!(
                es: "ya existe un archivo con ese nombre",
                en: "a file with that name already exists"
            ));
        }
        let dest_text = dest
            .to_str()
            .ok_or_else(|| anyhow::anyhow!(crate::tr!(es: "ruta no válida", en: "invalid path")))?;
        self.conn.execute("VACUUM INTO ?1", params![dest_text])?;
        let verify = || -> anyhow::Result<usize> {
            // Read-write: the FTS5 part of `integrity_check` needs it (it is our copy).
            let copy =
                Connection::open_with_flags(dest, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            let check: String = copy.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            if check != "ok" {
                anyhow::bail!(crate::trf!(
                    es: "la copia no está íntegra: {check}",
                    en: "the copy is damaged: {check}"
                ));
            }
            let copied: i64 =
                copy.query_row("SELECT COUNT(*) FROM recordings", [], |r| r.get(0))?;
            let original: i64 =
                self.conn
                    .query_row("SELECT COUNT(*) FROM recordings", [], |r| r.get(0))?;
            if copied != original {
                anyhow::bail!(crate::tr!(
                    es: "la copia no tiene todas las grabaciones",
                    en: "the copy is missing some recordings"
                ));
            }
            Ok(usize::try_from(copied).unwrap_or(0))
        };
        match verify() {
            Ok(n) => Ok(n),
            Err(e) => {
                let _ = std::fs::remove_file(dest);
                Err(e)
            }
        }
    }

    fn init(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS recording_sessions (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id   TEXT NOT NULL UNIQUE,
                session_dir  TEXT NOT NULL,
                status       TEXT NOT NULL DEFAULT 'active',
                created_at   TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );",
        )?;

        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS recording_chunks (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id   TEXT NOT NULL,
                chunk_index  INTEGER NOT NULL,
                chunk_path   TEXT NOT NULL,
                status       TEXT NOT NULL DEFAULT 'pending',
                created_at   TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                UNIQUE(session_id, chunk_index)
            );",
        )?;

        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS recordings (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                filename      TEXT NOT NULL,
                filepath      TEXT NOT NULL,
                created_at    TEXT NOT NULL,
                duration_secs REAL NOT NULL DEFAULT 0.0,
                ollama_used   INTEGER NOT NULL DEFAULT 0,
                ollama_model  TEXT,
                title         TEXT,
                tags          TEXT,
                meeting_id    TEXT,
                source_app    TEXT,
                sample_rate   INTEGER,
                channels      INTEGER,
                language      TEXT,
                has_transcript INTEGER NOT NULL DEFAULT 0,
                has_summaries  INTEGER NOT NULL DEFAULT 0,
                is_favorite    INTEGER NOT NULL DEFAULT 0,
                category       TEXT
            );",
        )?;

        // Migration: add missing columns if they don't exist
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN title TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN tags TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN meeting_id TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN source_app TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN sample_rate INTEGER", []);
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN channels INTEGER", []);
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN language TEXT", []);
        let _ = self.conn.execute(
            "ALTER TABLE recordings ADD COLUMN has_transcript INTEGER DEFAULT 0",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE recordings ADD COLUMN has_summaries INTEGER DEFAULT 0",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE recordings ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN category TEXT", []);
        // Soft delete: recordings with a value here live in the trash.
        let _ = self
            .conn
            .execute("ALTER TABLE recordings ADD COLUMN deleted_at TEXT", []);

        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS transcript_segments (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                recording_id  INTEGER NOT NULL,
                start_sec     REAL NOT NULL,
                end_sec       REAL NOT NULL,
                text          TEXT NOT NULL,
                speaker_label TEXT,
                FOREIGN KEY (recording_id) REFERENCES recordings(id) ON DELETE CASCADE
            );",
        )?;

        // Migration: add speaker_label if not exists
        let _ = self.conn.execute(
            "ALTER TABLE transcript_segments ADD COLUMN speaker_label TEXT",
            [],
        );
        // Reversible user edits: the original `text` is never overwritten.
        let _ = self.conn.execute(
            "ALTER TABLE transcript_segments ADD COLUMN edited_text TEXT",
            [],
        );
        // Dual-track capture: which track a segment comes from.
        let _ = self
            .conn
            .execute("ALTER TABLE transcript_segments ADD COLUMN track TEXT", []);

        // Dual-track capture: sessions are linked to the recording they produced.
        let _ = self.conn.execute(
            "ALTER TABLE recording_sessions ADD COLUMN recording_id INTEGER",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE recording_sessions ADD COLUMN finished_at TEXT",
            [],
        );
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS track_parts (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id    TEXT NOT NULL,
                recording_id  INTEGER,
                track         TEXT NOT NULL,
                part_index    INTEGER NOT NULL,
                path          TEXT NOT NULL,
                start_sample  INTEGER NOT NULL,
                length        INTEGER NOT NULL,
                sample_rate   INTEGER NOT NULL,
                status        TEXT NOT NULL DEFAULT 'complete',
                hash          TEXT,
                created_at    TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                UNIQUE(session_id, track, part_index)
            );
            CREATE INDEX IF NOT EXISTS idx_track_parts_recording ON track_parts(recording_id);
            CREATE TABLE IF NOT EXISTS recording_events (
                id               INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id       TEXT NOT NULL,
                recording_id     INTEGER,
                position_samples INTEGER NOT NULL,
                sample_rate      INTEGER NOT NULL,
                wall_time        TEXT NOT NULL,
                kind             TEXT NOT NULL,
                track            TEXT,
                note             TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_recording_events_session ON recording_events(session_id);",
        )?;

        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS highlights (
                id             INTEGER PRIMARY KEY AUTOINCREMENT,
                recording_id   INTEGER NOT NULL,
                timestamp_sec  REAL NOT NULL,
                label          TEXT,
                FOREIGN KEY (recording_id) REFERENCES recordings(id) ON DELETE CASCADE
            );",
        )?;

        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS summaries (
                id                INTEGER PRIMARY KEY AUTOINCREMENT,
                recording_id      INTEGER NOT NULL,
                template          TEXT NOT NULL,
                content           TEXT NOT NULL,
                model_name        TEXT,
                is_thinking_model INTEGER NOT NULL DEFAULT 0,
                raw_thinking      TEXT,
                FOREIGN KEY (recording_id) REFERENCES recordings(id) ON DELETE CASCADE
            );",
        )?;

        // Migration: add raw_thinking if not exists
        let _ = self
            .conn
            .execute("ALTER TABLE summaries ADD COLUMN raw_thinking TEXT", []);

        self.conn.execute_batch(
            // SQL (data). i18n-ignore
            "CREATE TABLE IF NOT EXISTS user_settings (
                id                         INTEGER PRIMARY KEY,
                language_default           TEXT NOT NULL DEFAULT 'es',
                hotkey_start_stop          TEXT NOT NULL DEFAULT 'Ctrl+Shift+R',
                hotkey_highlight           TEXT NOT NULL DEFAULT 'Ctrl+Shift+H',
                audio_input_device         TEXT,
                whisper_model_path         TEXT NOT NULL DEFAULT 'models/ggml-medium-q5_0.bin',
                whisper_use_gpu            INTEGER NOT NULL DEFAULT 1,
                ollama_host                TEXT NOT NULL DEFAULT 'localhost',
                ollama_port                INTEGER NOT NULL DEFAULT 11434,
                use_ollama_for_stt         INTEGER NOT NULL DEFAULT 0,
                summary_model              TEXT NOT NULL DEFAULT 'llama3.2',
                summary_stream_mode        TEXT NOT NULL DEFAULT 'auto',
                summary_thinking_policy    TEXT NOT NULL DEFAULT 'hide_thinking',
                custom_prompt_executive    TEXT,
                custom_prompt_tasks        TEXT,
                custom_prompt_decisions    TEXT
            );",
        )?;

        // Migration: add new settings columns if they don't exist
        let _ = self.conn.execute(
            "ALTER TABLE user_settings ADD COLUMN whisper_use_gpu INTEGER DEFAULT 1",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE user_settings ADD COLUMN use_ollama_for_stt INTEGER DEFAULT 0",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE user_settings ADD COLUMN summary_model TEXT DEFAULT 'llama3.2'",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE user_settings ADD COLUMN summary_stream_mode TEXT DEFAULT 'auto'",
            [],
        );
        let _ = self
            .conn
            .execute("ALTER TABLE user_settings ADD COLUMN summary_thinking_policy TEXT DEFAULT 'hide_thinking'", []);
        let _ = self.conn.execute(
            "ALTER TABLE user_settings ADD COLUMN custom_prompt_executive TEXT",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE user_settings ADD COLUMN custom_prompt_tasks TEXT",
            [],
        );
        let _ = self.conn.execute(
            "ALTER TABLE user_settings ADD COLUMN custom_prompt_decisions TEXT",
            [],
        );

        // Insert default settings if not exists
        self.conn
            .execute("INSERT OR IGNORE INTO user_settings (id) VALUES (1)", [])?;

        // Meeting metadata from the browser extension (optional; new recordings only).
        crate::meeting::migrate(&self.conn)?;
        // Marked moments (after `highlights`, whose rows it copies once).
        crate::moments::migrate(&self.conn)?;

        Ok(())
    }

    pub fn insert_recording(&self, record: NewRecording<'_>) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO recordings (filename, filepath, created_at, duration_secs, ollama_used, ollama_model, title, tags)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                record.filename,
                record.filepath,
                record.created_at,
                record.duration_secs,
                record.ollama_used as i64,
                record.ollama_model,
                record.title,
                record.tags,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_recording_title_and_tags(
        &self,
        recording_id: i64,
        title: Option<&str>,
        tags: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE recordings SET title = ?1, tags = ?2 WHERE id = ?3",
            params![title, tags, recording_id],
        )?;
        Ok(())
    }

    /// Renames a recording. The title is trimmed; a blank title is stored as NULL so the
    /// UI falls back to the filename. `tags` are left untouched.
    pub fn update_recording_title(&self, recording_id: i64, title: Option<&str>) -> Result<()> {
        // A typed title is the user's: the AI never replaces it afterwards.
        self.conn.execute(
            "UPDATE recordings SET title = ?1,
                    title_source = CASE WHEN ?1 IS NULL THEN NULL ELSE 'user' END
             WHERE id = ?2",
            params![normalize_optional_text(title), recording_id],
        )?;
        Ok(())
    }

    /// Stores a generated title and tags unless the user already named the recording
    /// (checked in the same statement, so a rename during processing always wins).
    /// Returns `true` when the title was written.
    pub fn set_generated_title_and_tags(
        &self,
        recording_id: i64,
        title: Option<&str>,
        tags: Option<&str>,
    ) -> Result<bool> {
        if let Some(tags) = normalize_optional_text(tags) {
            self.conn.execute(
                "UPDATE recordings SET tags = ?1 WHERE id = ?2",
                params![tags, recording_id],
            )?;
        }
        let Some(title) = normalize_optional_text(title) else {
            return Ok(false);
        };
        let changed = self.conn.execute(
            "UPDATE recordings SET title = ?1, title_source = 'auto'
             WHERE id = ?2 AND COALESCE(title_source, '') <> 'user'
               AND (title IS NULL OR TRIM(title) = '' OR title_source = 'auto')",
            params![title, recording_id],
        )?;
        Ok(changed > 0)
    }

    /// Marks where the current title came from (`user` or `auto`).
    pub fn set_title_source(&self, recording_id: i64, source: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE recordings SET title_source = ?1 WHERE id = ?2",
            params![source, recording_id],
        )?;
        Ok(())
    }

    /// Marks or unmarks a recording as favorite.
    pub fn set_recording_favorite(&self, recording_id: i64, favorite: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE recordings SET is_favorite = ?1 WHERE id = ?2",
            params![favorite as i64, recording_id],
        )?;
        Ok(())
    }

    /// Assigns a category to a recording. The value is trimmed; a blank or `None`
    /// category clears it (stored as NULL).
    pub fn set_recording_category(&self, recording_id: i64, category: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE recordings SET category = ?1 WHERE id = ?2",
            params![normalize_optional_text(category), recording_id],
        )?;
        Ok(())
    }

    /// Sets the declared origin of a recording (`None` or blank clears it).
    pub fn set_recording_source_app(
        &self,
        recording_id: i64,
        source_app: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE recordings SET source_app = ?1 WHERE id = ?2",
            params![normalize_optional_text(source_app), recording_id],
        )?;
        Ok(())
    }

    /// Returns the distinct non-null categories in use, sorted case-insensitively.
    pub fn list_categories(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT category FROM recordings
             WHERE category IS NOT NULL AND TRIM(category) <> '' AND deleted_at IS NULL",
        )?;
        let mut categories = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>>>()?;
        categories.sort_by_key(|c| c.to_lowercase());
        Ok(categories)
    }

    /// Recordings in the library (not in the trash), newest first.
    pub fn list_recordings(&self) -> Result<Vec<RecordingEntry>> {
        self.query_recordings("WHERE deleted_at IS NULL ORDER BY id DESC")
    }

    /// Recordings in the trash, most recently trashed first.
    pub fn list_trash(&self) -> Result<Vec<RecordingEntry>> {
        self.query_recordings("WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id DESC")
    }

    fn query_recordings(&self, tail: &str) -> Result<Vec<RecordingEntry>> {
        let sql = format!(
            "SELECT id, filename, filepath, created_at, duration_secs, ollama_used, ollama_model,
                    title, tags, meeting_id, source_app, sample_rate, channels, language,
                    has_transcript, has_summaries, is_favorite, category, deleted_at,
                    title_source, transcript_revision
             FROM recordings {tail}"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], recording_from_row)?;
        rows.collect()
    }

    /// Sends recordings to the trash (soft delete). Files and child rows are kept.
    pub fn move_to_trash(&self, ids: &[i64]) -> Result<()> {
        self.set_deleted_at(ids, true)
    }

    /// Brings recordings back from the trash.
    pub fn restore_from_trash(&self, ids: &[i64]) -> Result<()> {
        self.set_deleted_at(ids, false)
    }

    fn set_deleted_at(&self, ids: &[i64], trashed: bool) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let value = if trashed {
            "datetime('now', 'localtime')"
        } else {
            "NULL"
        };
        let placeholders = vec!["?"; ids.len()].join(", ");
        let sql =
            format!("UPDATE recordings SET deleted_at = {value} WHERE id IN ({placeholders})");
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(&sql, params_from_iter(ids.iter()))?;
        tx.commit()
    }

    /// Deletes a recording and all its rows (segments, highlights, summaries) in one
    /// transaction. Returns the files that belonged to it so the caller can remove them
    /// after the user confirms; the database never touches the disk. Unknown ids return
    /// an empty list.
    pub fn delete_permanently(&self, id: i64) -> Result<Vec<PathBuf>> {
        let tx = self.conn.unchecked_transaction()?;
        let filepath: Option<String> = match tx.query_row(
            "SELECT filepath FROM recordings WHERE id = ?1",
            params![id],
            |row| row.get(0),
        ) {
            Ok(path) => Some(path),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e),
        };
        let Some(filepath) = filepath else {
            return Ok(Vec::new());
        };
        let mut files = recording_files(&filepath);
        {
            let mut stmt = tx.prepare("SELECT path FROM track_parts WHERE recording_id = ?1")?;
            let parts = stmt.query_map(params![id], |row| row.get::<_, String>(0))?;
            let mut session_dirs: Vec<PathBuf> = Vec::new();
            for part in parts {
                let part = PathBuf::from(part?);
                if let Some(dir) = part.parent() {
                    if !session_dirs.iter().any(|d| d == dir) {
                        session_dirs.push(dir.to_path_buf());
                    }
                }
                files.push(part);
            }
            // Single-track listening copies made by the player ("Micrófono" / "Sistema").
            for dir in session_dirs {
                for track in crate::capture::TrackKind::ALL {
                    files.push(crate::capture::assemble::isolated_track_path(&dir, track));
                    files.push(crate::capture::assemble::legacy_isolated_track_path(
                        &dir, track,
                    ));
                }
            }
        }
        // Meeting metadata (participant names) goes with the recording.
        crate::meeting::delete_for_recording(&tx, id)?;
        crate::moments::delete_for_recording(&tx, id)?;
        // Explicit deletes: legacy tables were created without ON DELETE CASCADE.
        for table in [
            "transcript_segments",
            "highlights",
            "summaries",
            "track_parts",
            "recording_events",
            "jobs",
            "actions",
            "artifacts",
            "recording_voices",
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE recording_id = ?1"),
                params![id],
            )?;
        }
        tx.execute("DELETE FROM recordings WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(files)
    }

    /// Permanently deletes a recording's rows (see [`Database::delete_permanently`]).
    pub fn delete_recording(&self, id: i64) -> Result<()> {
        self.delete_permanently(id).map(|_| ())
    }

    /// `true` when any recording (trashed ones included) still stores `filepath`. A
    /// recording folder shared by two rows (a recovery registered twice) is not deleted.
    pub fn is_filepath_in_use(&self, filepath: &str) -> Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM recordings WHERE filepath = ?1)",
            params![filepath],
            |row| row.get(0),
        )
    }

    // Transcript segments methods
    pub fn insert_segment(
        &self,
        recording_id: i64,
        start_sec: f64,
        end_sec: f64,
        text: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO transcript_segments (recording_id, start_sec, end_sec, text)
             VALUES (?1, ?2, ?3, ?4)",
            params![recording_id, start_sec, end_sec, text],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Inserts a segment transcribed from one capture track, with its voice label.
    pub fn insert_track_segment(
        &self,
        recording_id: i64,
        start_sec: f64,
        end_sec: f64,
        text: &str,
        track: &str,
        speaker_label: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO transcript_segments
                (recording_id, start_sec, end_sec, text, track, speaker_label)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![recording_id, start_sec, end_sec, text, track, speaker_label],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Removes the segments of a recording (before transcribing it again).
    pub fn delete_segments(&self, recording_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM transcript_segments WHERE recording_id = ?1",
            params![recording_id],
        )?;
        Ok(())
    }

    pub fn get_segments_by_recording(&self, recording_id: i64) -> Result<Vec<TranscriptSegment>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SEGMENT_COLUMNS}
             FROM transcript_segments WHERE recording_id = ?1 ORDER BY start_sec, id"
        ))?;
        let rows = stmt.query_map(params![recording_id], segment_from_row)?;
        rows.collect()
    }

    /// Stores a user edit of a segment without touching the original text. A blank edit,
    /// or one equal to the text shown without it, clears the edit. Results of the AI
    /// for the recording become stale (their old versions are kept).
    pub fn update_segment_text(&self, segment_id: i64, edited: Option<&str>) -> Result<()> {
        let edited = normalize_optional_text(edited).map(str::to_string);
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE transcript_segments
             SET edited_text = CASE
                 WHEN ?1 IS NULL OR ?1 = TRIM(COALESCE(corrected_text, text)) THEN NULL
                 ELSE ?1 END
             WHERE id = ?2 AND COALESCE(edited_text, '') <> COALESCE(
                 CASE WHEN ?1 IS NULL OR ?1 = TRIM(COALESCE(corrected_text, text)) THEN NULL
                 ELSE ?1 END, '')",
            params![edited, segment_id],
        )?;
        if changed > 0 {
            bump_revision_of_segment(&tx, segment_id)?;
        }
        tx.commit()
    }

    /// Assigns a segment to another voice (manual correction, no biometrics).
    pub fn set_segment_speaker(&self, segment_id: i64, voice_key: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE transcript_segments SET speaker_label = ?1
             WHERE id = ?2 AND COALESCE(speaker_label, '') <> ?1",
            params![voice_key, segment_id],
        )?;
        if changed > 0 {
            bump_revision_of_segment(&tx, segment_id)?;
        }
        tx.commit()
    }

    /// Replaces every segment of a recording in one transaction (a new transcription):
    /// the index follows through triggers and AI results become stale.
    pub fn replace_segments(&self, recording_id: i64, segments: &[NewSegment<'_>]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM transcript_segments WHERE recording_id = ?1",
            params![recording_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO transcript_segments
                    (recording_id, start_sec, end_sec, text, track, speaker_label)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for s in segments {
                stmt.execute(params![
                    recording_id,
                    s.start_sec,
                    s.end_sec,
                    s.text,
                    s.track,
                    s.speaker_label
                ])?;
            }
        }
        tx.execute(
            "UPDATE recordings SET has_transcript = ?1 WHERE id = ?2",
            params![!segments.is_empty() as i64, recording_id],
        )?;
        bump_revision(&tx, recording_id)?;
        tx.commit()
    }

    /// Stores AI corrections (`segment id → text`) of one recording in one transaction.
    /// Ids of other recordings are ignored. Returns how many segments changed.
    pub fn apply_corrections(
        &self,
        recording_id: i64,
        corrections: &[(i64, String)],
    ) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = 0;
        {
            let mut stmt = tx.prepare(
                "UPDATE transcript_segments
                 SET corrected_text = CASE WHEN ?1 = TRIM(text) THEN NULL ELSE ?1 END
                 WHERE id = ?2 AND recording_id = ?3
                   AND COALESCE(corrected_text, '') <> CASE WHEN ?1 = TRIM(text) THEN '' ELSE ?1 END",
            )?;
            for (id, text) in corrections {
                changed += stmt.execute(params![text.trim(), id, recording_id])?;
            }
        }
        if changed > 0 {
            bump_revision(&tx, recording_id)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Current transcript revision of a recording (0 when unknown).
    pub fn transcript_revision(&self, recording_id: i64) -> Result<i64> {
        match self.conn.query_row(
            "SELECT transcript_revision FROM recordings WHERE id = ?1",
            params![recording_id],
            |row| row.get(0),
        ) {
            Ok(rev) => Ok(rev),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// One recording by id, in the library or in the trash.
    pub fn get_recording(&self, recording_id: i64) -> Result<Option<RecordingEntry>> {
        let rows = self.query_recordings(&format!("WHERE id = {}", recording_id))?;
        Ok(rows.into_iter().next())
    }

    /// Discards the user edit of a segment, showing the original text again.
    pub fn restore_segment_text(&self, segment_id: i64) -> Result<()> {
        self.update_segment_text(segment_id, None)
    }

    // Highlights methods
    pub fn insert_highlight(
        &self,
        recording_id: i64,
        timestamp_sec: f64,
        label: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO highlights (recording_id, timestamp_sec, label)
             VALUES (?1, ?2, ?3)",
            params![recording_id, timestamp_sec, label],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn get_highlights_by_recording(&self, recording_id: i64) -> Result<Vec<Highlight>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, recording_id, timestamp_sec, label
             FROM highlights WHERE recording_id = ?1 ORDER BY timestamp_sec",
        )?;
        let rows = stmt.query_map(params![recording_id], |row| {
            Ok(Highlight {
                id: row.get(0)?,
                recording_id: row.get(1)?,
                timestamp_sec: row.get(2)?,
                label: row.get(3)?,
            })
        })?;
        let mut highlights = Vec::new();
        for row in rows {
            highlights.push(row?);
        }
        Ok(highlights)
    }

    // Summaries methods
    pub fn insert_summary(
        &self,
        recording_id: i64,
        template: &str,
        content: &str,
        model_name: Option<&str>,
        is_thinking_model: bool,
        raw_thinking: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO summaries (recording_id, template, content, model_name, is_thinking_model, raw_thinking)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                recording_id,
                template,
                content,
                model_name,
                is_thinking_model as i64,
                raw_thinking,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn get_summaries_by_recording(&self, recording_id: i64) -> Result<Vec<Summary>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, recording_id, template, content, model_name, is_thinking_model, raw_thinking
             FROM summaries WHERE recording_id = ?1",
        )?;
        let rows = stmt.query_map(params![recording_id], |row| {
            Ok(Summary {
                id: row.get(0)?,
                recording_id: row.get(1)?,
                template: row.get(2)?,
                content: row.get(3)?,
                model_name: row.get(4)?,
                is_thinking_model: row.get::<_, i64>(5)? != 0,
                raw_thinking: row.get(6)?,
            })
        })?;
        let mut summaries = Vec::new();
        for row in rows {
            summaries.push(row?);
        }
        Ok(summaries)
    }

    // User settings methods
    pub fn save_settings(&self, settings: &UserSettings) -> Result<()> {
        self.conn.execute(
            "UPDATE user_settings SET 
                language_default = ?1,
                hotkey_start_stop = ?2,
                hotkey_highlight = ?3,
                audio_input_device = ?4,
                whisper_model_path = ?5,
                whisper_use_gpu = ?6,
                ollama_host = ?7,
                ollama_port = ?8,
                use_ollama_for_stt = ?9,
                summary_model = ?10,
                summary_stream_mode = ?11,
                summary_thinking_policy = ?12,
                custom_prompt_executive = ?13,
                custom_prompt_tasks = ?14,
                custom_prompt_decisions = ?15
             WHERE id = 1",
            params![
                settings.language_default,
                settings.hotkey_start_stop,
                settings.hotkey_highlight,
                settings.audio_input_device,
                settings.whisper_model_path,
                settings.whisper_use_gpu as i64,
                settings.ollama_host,
                settings.ollama_port,
                settings.use_ollama_for_stt as i64,
                settings.summary_model,
                settings.summary_stream_mode,
                settings.summary_thinking_policy,
                settings.custom_prompt_executive,
                settings.custom_prompt_tasks,
                settings.custom_prompt_decisions,
            ],
        )?;
        Ok(())
    }

    pub fn load_settings(&self) -> Result<UserSettings> {
        let mut stmt = self.conn.prepare(
            "SELECT id, language_default, hotkey_start_stop, hotkey_highlight,
                    audio_input_device, whisper_model_path, whisper_use_gpu, ollama_host, ollama_port,
                    use_ollama_for_stt, summary_model, summary_stream_mode, summary_thinking_policy,
                    custom_prompt_executive, custom_prompt_tasks, custom_prompt_decisions
             FROM user_settings WHERE id = 1",
        )?;
        let settings = stmt.query_row([], |row| {
            Ok(UserSettings {
                id: row.get(0)?,
                language_default: row.get(1)?,
                hotkey_start_stop: row.get(2)?,
                hotkey_highlight: row.get(3)?,
                audio_input_device: row.get(4)?,
                whisper_model_path: row.get(5)?,
                whisper_use_gpu: row.get::<_, i64>(6)? != 0,
                ollama_host: row.get(7)?,
                ollama_port: row.get(8)?,
                use_ollama_for_stt: row.get::<_, i64>(9)? != 0,
                summary_model: row.get(10)?,
                summary_stream_mode: row.get(11)?,
                summary_thinking_policy: row.get(12)?,
                custom_prompt_executive: row.get(13)?,
                custom_prompt_tasks: row.get(14)?,
                custom_prompt_decisions: row.get(15)?,
            })
        })?;
        Ok(settings)
    }

    pub fn mark_recording_has_transcript(&self, recording_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE recordings SET has_transcript = 1 WHERE id = ?1",
            params![recording_id],
        )?;
        Ok(())
    }

    pub fn mark_recording_has_summaries(&self, recording_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE recordings SET has_summaries = 1 WHERE id = ?1",
            params![recording_id],
        )?;
        Ok(())
    }

    pub fn insert_recording_session(&self, session_id: &str, session_dir: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT OR IGNORE INTO recording_sessions (session_id, session_dir, status)
             VALUES (?1, ?2, 'active')",
            params![session_id, session_dir],
        )?;

        self.conn.query_row(
            "SELECT id FROM recording_sessions WHERE session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )
    }

    pub fn insert_recording_chunk(
        &self,
        session_id: &str,
        chunk_index: i64,
        chunk_path: &str,
        status: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT OR REPLACE INTO recording_chunks (session_id, chunk_index, chunk_path, status)
             VALUES (?1, ?2, ?3, ?4)",
            params![session_id, chunk_index, chunk_path, status],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_recording_chunks(&self, session_id: &str) -> Result<Vec<RecordingChunkRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, chunk_index, chunk_path, status
             FROM recording_chunks
             WHERE session_id = ?1
             ORDER BY chunk_index ASC",
        )?;

        let rows = stmt.query_map(params![session_id], |row| {
            Ok(RecordingChunkRow {
                id: row.get(0)?,
                session_id: row.get(1)?,
                chunk_index: row.get(2)?,
                chunk_path: resolve_stored(row.get(3)?),
                status: row.get(4)?,
            })
        })?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Registers (or updates) a closed part. Idempotent per session, track and index.
    pub fn upsert_track_part(&self, part: &TrackPartRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO track_parts
                (session_id, recording_id, track, part_index, path, start_sample, length,
                 sample_rate, status, hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(session_id, track, part_index) DO UPDATE SET
                path = excluded.path, start_sample = excluded.start_sample,
                length = excluded.length, sample_rate = excluded.sample_rate,
                status = excluded.status, hash = excluded.hash,
                recording_id = COALESCE(excluded.recording_id, track_parts.recording_id)",
            params![
                part.session_id,
                part.recording_id,
                part.track,
                part.part_index,
                part.path,
                part.start_sample,
                part.length,
                part.sample_rate,
                part.status,
                part.hash,
            ],
        )?;
        Ok(())
    }

    fn track_parts_where(
        &self,
        filter: &str,
        value: &dyn rusqlite::ToSql,
    ) -> Result<Vec<TrackPartRow>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT session_id, track, part_index, path, start_sample, length, sample_rate,
                    status, hash, recording_id
             FROM track_parts WHERE {filter} ORDER BY track, part_index"
        ))?;
        let rows = stmt.query_map([value], |row| {
            Ok(TrackPartRow {
                session_id: row.get(0)?,
                track: row.get(1)?,
                part_index: row.get(2)?,
                path: resolve_stored(row.get(3)?),
                start_sample: row.get(4)?,
                length: row.get(5)?,
                sample_rate: row.get(6)?,
                status: row.get(7)?,
                hash: row.get(8)?,
                recording_id: row.get(9)?,
            })
        })?;
        rows.collect()
    }

    pub fn list_track_parts(&self, session_id: &str) -> Result<Vec<TrackPartRow>> {
        self.track_parts_where("session_id = ?1", &session_id)
    }

    /// Tracks (`mic`, `system`) each recording has parts of, in one query (recordings
    /// made before tracks existed are absent).
    pub fn track_kinds_by_recording(&self) -> Result<std::collections::HashMap<i64, Vec<String>>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT recording_id, track FROM track_parts
             WHERE recording_id IS NOT NULL ORDER BY recording_id, track",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut kinds: std::collections::HashMap<i64, Vec<String>> = Default::default();
        for row in rows {
            let (id, track) = row?;
            kinds.entry(id).or_default().push(track);
        }
        Ok(kinds)
    }

    pub fn list_track_parts_for_recording(&self, recording_id: i64) -> Result<Vec<TrackPartRow>> {
        self.track_parts_where("recording_id = ?1", &recording_id)
    }

    pub fn insert_recording_event(&self, event: &RecordingEventRow) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO recording_events
                (session_id, recording_id, position_samples, sample_rate, wall_time, kind,
                 track, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                event.session_id,
                event.recording_id,
                event.position_samples,
                event.sample_rate,
                event.wall_time,
                event.kind,
                event.track,
                event.note,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_recording_events(&self, session_id: &str) -> Result<Vec<RecordingEventRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, recording_id, position_samples, sample_rate, wall_time,
                    kind, track, note
             FROM recording_events WHERE session_id = ?1 ORDER BY position_samples, id",
        )?;
        let rows = stmt.query_map(params![session_id], |row| {
            Ok(RecordingEventRow {
                id: row.get(0)?,
                session_id: row.get(1)?,
                recording_id: row.get(2)?,
                position_samples: row.get(3)?,
                sample_rate: row.get(4)?,
                wall_time: row.get(5)?,
                kind: row.get(6)?,
                track: row.get(7)?,
                note: row.get(8)?,
            })
        })?;
        rows.collect()
    }

    /// Links a finished capture session (its parts and events) to its recording and
    /// marks the session `finished`, in one transaction.
    pub fn link_session_to_recording(&self, session_id: &str, recording_id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for table in ["track_parts", "recording_events", "recording_moments"] {
            tx.execute(
                &format!("UPDATE {table} SET recording_id = ?1 WHERE session_id = ?2"),
                params![recording_id, session_id],
            )?;
        }
        tx.execute(
            "UPDATE recording_sessions
             SET recording_id = ?1, status = 'finished', finished_at = CURRENT_TIMESTAMP
             WHERE session_id = ?2",
            params![recording_id, session_id],
        )?;
        tx.commit()
    }

    /// Sets the status of a capture session (`active`, `finished`, `discarded`, `dismissed`).
    pub fn set_session_status(&self, session_id: &str, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE recording_sessions SET status = ?1 WHERE session_id = ?2",
            params![status, session_id],
        )?;
        Ok(())
    }

    /// Session id and folder of the capture that produced `recording_id`.
    pub fn session_of_recording(&self, recording_id: i64) -> Result<Option<(String, String)>> {
        match self.conn.query_row(
            "SELECT session_id, session_dir FROM recording_sessions WHERE recording_id = ?1",
            params![recording_id],
            |row| Ok((row.get(0)?, resolve_stored(row.get(1)?))),
        ) {
            Ok(found) => Ok(Some(found)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Stores what the capture knew about a new recording: declared origin, format.
    pub fn update_recording_capture_info(
        &self,
        recording_id: i64,
        source_app: Option<&str>,
        sample_rate: i32,
        channels: i32,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE recordings SET source_app = ?1, sample_rate = ?2, channels = ?3 WHERE id = ?4",
            params![
                normalize_optional_text(source_app),
                sample_rate,
                channels,
                recording_id
            ],
        )?;
        Ok(())
    }

    pub fn list_recoverable_sessions(&self) -> Result<Vec<RecordingSessionRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, session_dir, status
             FROM recording_sessions
             WHERE status = 'active'
             ORDER BY id DESC",
        )?;

        let rows = stmt.query_map([], |row| {
            Ok(RecordingSessionRow {
                id: row.get(0)?,
                session_id: row.get(1)?,
                session_dir: resolve_stored(row.get(2)?),
                status: row.get(3)?,
            })
        })?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

/// Columns that store absolute paths (rebased by [`Database::rebase_snap_paths`]).
pub const STORED_PATH_COLUMNS: [(&str, &str); 5] = [
    ("recordings", "filepath"),
    ("recording_sessions", "session_dir"),
    ("recording_chunks", "chunk_path"),
    ("track_parts", "path"),
    ("user_settings", "whisper_model_path"),
];

/// Escapes `%`, `_` and backslashes for a `LIKE … ESCAPE` pattern (backslash escape).
fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Read-time fallback for a stored path whose snap revision folder is gone: the
/// rebased path when only that one exists (see [`crate::snap_paths`]).
fn resolve_entry_path(stored: &str, env: Option<&crate::snap_paths::SnapEnv>) -> String {
    match env {
        Some(env) => crate::snap_paths::resolve_stored_path_in(stored, env),
        None => stored.to_string(),
    }
}

/// [`resolve_entry_path`] with the running snap environment (none outside a snap).
fn resolve_stored(stored: String) -> String {
    match crate::snap_paths::SnapEnv::from_env() {
        Some(env) => resolve_entry_path(&stored, Some(&env)),
        None => stored,
    }
}

fn recording_from_row(row: &Row<'_>) -> Result<RecordingEntry> {
    Ok(RecordingEntry {
        id: row.get(0)?,
        filename: row.get(1)?,
        filepath: resolve_stored(row.get(2)?),
        created_at: row.get(3)?,
        duration_secs: row.get(4)?,
        ollama_used: row.get::<_, i64>(5)? != 0,
        ollama_model: row.get(6)?,
        title: row.get(7)?,
        tags: row.get(8)?,
        meeting_id: row.get(9)?,
        source_app: row.get(10)?,
        sample_rate: row.get(11)?,
        channels: row.get(12)?,
        language: row.get(13)?,
        has_transcript: row.get::<_, i64>(14)? != 0,
        has_summaries: row.get::<_, i64>(15)? != 0,
        is_favorite: row.get::<_, i64>(16)? != 0,
        category: row.get(17)?,
        deleted_at: row.get(18)?,
        title_source: row.get(19)?,
        transcript_revision: row.get(20)?,
    })
}

/// A segment to store with [`Database::replace_segments`].
#[derive(Debug, Clone, Copy)]
pub struct NewSegment<'a> {
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: &'a str,
    pub track: Option<&'a str>,
    pub speaker_label: Option<&'a str>,
}

/// Increments the transcript revision of a recording and marks the AI results made
/// from an older revision as stale (they are kept as previous versions).
pub fn bump_revision(conn: &Connection, recording_id: i64) -> Result<i64> {
    conn.execute(
        "UPDATE recordings SET transcript_revision = transcript_revision + 1 WHERE id = ?1",
        params![recording_id],
    )?;
    let revision: i64 = conn.query_row(
        "SELECT transcript_revision FROM recordings WHERE id = ?1",
        params![recording_id],
        |row| row.get(0),
    )?;
    conn.execute(
        "UPDATE artifacts SET stale = 1 WHERE recording_id = ?1 AND transcript_revision < ?2",
        params![recording_id, revision],
    )?;
    Ok(revision)
}

fn bump_revision_of_segment(conn: &Connection, segment_id: i64) -> Result<()> {
    let recording_id: i64 = conn.query_row(
        "SELECT recording_id FROM transcript_segments WHERE id = ?1",
        params![segment_id],
        |row| row.get(0),
    )?;
    bump_revision(conn, recording_id).map(|_| ())
}

/// Most recent summary of `template` (highest id), e.g. after "Recalcular resúmenes".
pub fn latest_summary<'a>(summaries: &'a [Summary], template: &str) -> Option<&'a Summary> {
    summaries
        .iter()
        .filter(|s| s.template == template)
        .max_by_key(|s| s.id)
}

/// Files owned by a recording, derived from its stored transcript path: the audio mix
/// and the transcript (`.txt`), in either layout (see [`crate::recording_folder`]).
/// Legacy rows that store another path keep it.
pub fn recording_files(filepath: &str) -> Vec<PathBuf> {
    if filepath.ends_with(".txt") {
        vec![
            crate::recording_folder::mix_path_for_transcript(filepath),
            PathBuf::from(filepath),
        ]
    } else {
        vec![Path::new(filepath).to_path_buf()]
    }
}

/// Trims the value and maps blank strings to `None`.
fn normalize_optional_text(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_is_idempotent_with_session_tables() {
        let dir = tempfile::tempdir().expect("tempdir must be created");
        let db_path = dir.path().join("recordings.db");

        let db = Database::open(&db_path).expect("db open must work");
        let _ = db
            .insert_recording_session("sess-idempotent", "/tmp/sess-idempotent")
            .expect("insert session must work");

        let db2 = Database::open(&db_path).expect("second open must work");
        let sessions = db2
            .list_recoverable_sessions()
            .expect("list sessions must work");
        assert_eq!(sessions.len(), 1);
    }

    fn part(session: &str, track: &str, index: i64) -> TrackPartRow {
        TrackPartRow {
            session_id: session.to_string(),
            track: track.to_string(),
            part_index: index,
            path: format!("/rec/sessions/{session}/{track}_{index:04}.wav"),
            start_sample: index * 2_880_000,
            length: 2_880_000,
            sample_rate: 48_000,
            status: "complete".to_string(),
            hash: Some("fnv1a64:0".to_string()),
            recording_id: None,
        }
    }

    fn new_recording(db: &Database, name: &str) -> i64 {
        db.insert_recording(NewRecording {
            filename: name,
            filepath: &format!("/rec/{name}"),
            created_at: "2026-12-12 10:00:00",
            duration_secs: 120.0,
            ollama_used: false,
            ollama_model: None,
            title: None,
            tags: None,
        })
        .expect("insert recording")
    }

    #[test]
    fn track_kinds_by_recording_lists_each_track_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        db.insert_recording_session("s1", "/rec/sessions/s1")
            .expect("session");
        db.upsert_track_part(&part("s1", "mic", 0)).expect("insert");
        db.upsert_track_part(&part("s1", "mic", 1)).expect("insert");
        db.upsert_track_part(&part("s1", "system", 0))
            .expect("insert");
        db.insert_recording_session("s2", "/rec/sessions/s2")
            .expect("session");
        db.upsert_track_part(&part("s2", "mic", 0)).expect("insert");
        let both = new_recording(&db, "grabacion_1.txt");
        let mic_only = new_recording(&db, "grabacion_2.txt");
        let legacy = new_recording(&db, "grabacion_3.txt");
        db.link_session_to_recording("s1", both).expect("link");
        db.link_session_to_recording("s2", mic_only).expect("link");

        let kinds = db.track_kinds_by_recording().expect("kinds");
        assert_eq!(kinds[&both], vec!["mic".to_string(), "system".to_string()]);
        assert_eq!(kinds[&mic_only], vec!["mic".to_string()]);
        assert!(!kinds.contains_key(&legacy));
    }

    #[test]
    fn track_parts_upsert_is_idempotent_and_link_to_their_recording() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        db.insert_recording_session("s1", "/rec/sessions/s1")
            .expect("session");
        db.upsert_track_part(&part("s1", "mic", 0)).expect("insert");
        db.upsert_track_part(&part("s1", "system", 0))
            .expect("insert");
        let mut again = part("s1", "mic", 0);
        again.length = 1_000;
        db.upsert_track_part(&again).expect("upsert");
        let parts = db.list_track_parts("s1").expect("list");
        assert_eq!(
            parts.len(),
            2,
            "same session/track/index is updated, not duplicated"
        );
        assert_eq!(parts[0].length, 1_000);

        db.insert_recording_event(&RecordingEventRow {
            id: 0,
            session_id: "s1".into(),
            recording_id: None,
            position_samples: 96_000,
            sample_rate: 48_000,
            wall_time: "2026-12-12 10:00:02".into(),
            kind: "marker".into(),
            track: None,
            note: Some("idea".into()),
        })
        .expect("event");

        let rid = new_recording(&db, "grabacion_1.txt");
        db.link_session_to_recording("s1", rid).expect("link");
        let linked = db.list_track_parts_for_recording(rid).expect("list");
        assert_eq!(linked.len(), 2);
        assert!(linked.iter().all(|p| p.recording_id == Some(rid)));
        let events = db.list_recording_events("s1").expect("events");
        assert_eq!(events[0].recording_id, Some(rid));
        assert_eq!(events[0].kind, "marker");
        assert_eq!(
            db.session_of_recording(rid).expect("session"),
            Some(("s1".to_string(), "/rec/sessions/s1".to_string()))
        );
        assert!(
            db.list_recoverable_sessions().expect("active").is_empty(),
            "finished"
        );
        assert_eq!(db.session_of_recording(rid + 100).expect("none"), None);
    }

    #[test]
    fn permanent_delete_returns_part_files_and_removes_capture_rows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        db.insert_recording_session("s2", "/rec/sessions/s2")
            .expect("session");
        db.upsert_track_part(&part("s2", "mic", 0)).expect("part");
        let rid = new_recording(&db, "grabacion_2.txt");
        db.link_session_to_recording("s2", rid).expect("link");
        db.insert_track_segment(rid, 1.0, 2.0, "hola", "mic", "Micrófono")
            .expect("segment");
        let files = db.delete_permanently(rid).expect("delete");
        assert!(files.contains(&PathBuf::from("/rec/sessions/s2/mic_0000.wav")));
        assert!(files.contains(&PathBuf::from("/rec/grabacion_2.wav")));
        // The player's single-track copies go too.
        assert!(files.contains(&PathBuf::from("/rec/sessions/s2/escucha_mic.wav")));
        assert!(files.contains(&PathBuf::from("/rec/sessions/s2/escucha_system.wav")));
        // And the full-level copies written by 2.0.0.
        assert!(files.contains(&PathBuf::from("/rec/sessions/s2/pista_mic.wav")));
        assert!(files.contains(&PathBuf::from("/rec/sessions/s2/pista_system.wav")));
        assert!(db.list_track_parts("s2").expect("list").is_empty());
    }

    #[test]
    fn track_segments_keep_track_and_voice_label() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        let rid = new_recording(&db, "grabacion_3.txt");
        db.insert_track_segment(rid, 3.0, 4.0, "remoto", "system", "Sistema")
            .expect("segment");
        db.insert_track_segment(rid, 1.0, 2.0, "local", "mic", "Micrófono")
            .expect("segment");
        db.insert_segment(rid, 5.0, 6.0, "legacy").expect("legacy");
        let segments = db.get_segments_by_recording(rid).expect("segments");
        let tracks: Vec<Option<&str>> = segments.iter().map(|s| s.track.as_deref()).collect();
        assert_eq!(
            tracks,
            vec![Some("mic"), Some("system"), None],
            "chronological"
        );
        assert_eq!(segments[0].speaker_label.as_deref(), Some("Micrófono"));
        db.delete_segments(rid).expect("delete");
        assert!(db
            .get_segments_by_recording(rid)
            .expect("segments")
            .is_empty());
    }

    #[test]
    fn capture_info_is_stored_with_the_recording() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        let rid = new_recording(&db, "grabacion_4.txt");
        db.update_recording_capture_info(rid, Some(" Google Meet "), 48_000, 1)
            .expect("update");
        let entry = db
            .list_recordings()
            .expect("list")
            .into_iter()
            .find(|r| r.id == rid)
            .expect("entry");
        assert_eq!(entry.source_app.as_deref(), Some("Google Meet"));
        assert_eq!(entry.sample_rate, Some(48_000));
    }

    #[test]
    fn capture_migrations_are_idempotent_on_legacy_databases() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&path).expect("open");
            conn.execute_batch(
                "CREATE TABLE recording_sessions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL UNIQUE,
                    session_dir TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'active',
                    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
                 CREATE TABLE transcript_segments (
                    id INTEGER PRIMARY KEY AUTOINCREMENT, recording_id INTEGER NOT NULL,
                    start_sec REAL NOT NULL, end_sec REAL NOT NULL, text TEXT NOT NULL);
                 INSERT INTO recording_sessions (session_id, session_dir) VALUES ('old', '/x');",
            )
            .expect("legacy schema");
        }
        for _ in 0..3 {
            let db = Database::open(&path).expect("migrates");
            let columns: Vec<String> = db
                .conn
                .prepare("PRAGMA table_info(transcript_segments)")
                .expect("pragma")
                .query_map([], |row| row.get::<_, String>(1))
                .expect("query")
                .collect::<Result<_>>()
                .expect("columns");
            assert!(columns.contains(&"track".to_string()));
            assert_eq!(columns.iter().filter(|c| *c == "track").count(), 1);
        }
        let db = Database::open(&path).expect("open");
        assert_eq!(db.list_recoverable_sessions().expect("active").len(), 1);
        db.set_session_status("old", "dismissed").expect("status");
        assert!(db.list_recoverable_sessions().expect("active").is_empty());
    }

    #[test]
    fn stores_and_reads_chunk_metadata() {
        let dir = tempfile::tempdir().expect("tempdir must be created");
        let db_path = dir.path().join("recordings.db");
        let db = Database::open(&db_path).expect("db open must work");

        db.insert_recording_session("sess-1", "/tmp/sess-1")
            .expect("session insert must work");
        db.insert_recording_chunk("sess-1", 0, "/tmp/sess-1/chunk_0000.wav", "succeeded")
            .expect("chunk insert must work");
        db.insert_recording_chunk("sess-1", 1, "/tmp/sess-1/chunk_0001.wav", "failed")
            .expect("chunk insert must work");

        let chunks = db
            .list_recording_chunks("sess-1")
            .expect("list chunks must work");
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].chunk_index, 0);
        assert_eq!(chunks[1].status, "failed");
    }

    #[test]
    fn recoverable_sessions_returns_active_only() {
        let dir = tempfile::tempdir().expect("tempdir must be created");
        let db_path = dir.path().join("recordings.db");
        let db = Database::open(&db_path).expect("db open must work");

        db.insert_recording_session("sess-a", "/tmp/sess-a")
            .expect("session insert must work");

        let sessions = db
            .list_recoverable_sessions()
            .expect("list sessions must work");

        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "sess-a");
        assert_eq!(sessions[0].status, "active");
    }

    fn open_temp_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("tempdir must be created");
        let db_path = dir.path().join("recordings.db");
        let db = Database::open(&db_path).expect("db open must work");
        (dir, db)
    }

    fn insert_sample(db: &Database, filename: &str) -> i64 {
        db.insert_recording(NewRecording {
            filename,
            filepath: "/tmp/sample.wav",
            created_at: "2026-01-01 10:00:00",
            duration_secs: 12.0,
            ollama_used: false,
            ollama_model: None,
            title: Some("Original"),
            tags: Some("uno, dos"),
        })
        .expect("insert recording must work")
    }

    fn find_entry(db: &Database, id: i64) -> RecordingEntry {
        db.list_recordings()
            .expect("list recordings must work")
            .into_iter()
            .find(|e| e.id == id)
            .expect("recording must exist")
    }

    fn recordings_columns(db_path: &PathBuf) -> Vec<String> {
        let conn = Connection::open(db_path).expect("raw open must work");
        let mut stmt = conn
            .prepare("PRAGMA table_info(recordings)")
            .expect("pragma must prepare");
        let cols = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .expect("pragma must run")
            .collect::<Result<Vec<_>>>()
            .expect("pragma rows must map");
        cols
    }

    #[test]
    fn migration_adds_favorite_and_category_to_legacy_schema() {
        let dir = tempfile::tempdir().expect("tempdir must be created");
        let db_path = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&db_path).expect("raw open must work");
            conn.execute_batch(
                "CREATE TABLE recordings (
                    id            INTEGER PRIMARY KEY AUTOINCREMENT,
                    filename      TEXT NOT NULL,
                    filepath      TEXT NOT NULL,
                    created_at    TEXT NOT NULL,
                    duration_secs REAL NOT NULL DEFAULT 0.0,
                    ollama_used   INTEGER NOT NULL DEFAULT 0,
                    ollama_model  TEXT,
                    title         TEXT,
                    tags          TEXT
                );
                INSERT INTO recordings (filename, filepath, created_at)
                VALUES ('old.wav', '/tmp/old.wav', '2025-01-01 00:00:00');",
            )
            .expect("legacy schema must be created");
        }

        let db = Database::open(&db_path).expect("migrating open must work");
        let entries = db.list_recordings().expect("list must work");
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].is_favorite);
        assert_eq!(entries[0].category, None);
        drop(db);

        let db2 = Database::open(&db_path).expect("second open must be idempotent");
        assert_eq!(db2.list_recordings().expect("list must work").len(), 1);

        let cols = recordings_columns(&db_path);
        assert_eq!(cols.iter().filter(|c| *c == "is_favorite").count(), 1);
        assert_eq!(cols.iter().filter(|c| *c == "category").count(), 1);
    }

    #[test]
    fn favorite_round_trips_through_list_recordings() {
        let (_dir, db) = open_temp_db();
        let id = insert_sample(&db, "fav.wav");
        assert!(!find_entry(&db, id).is_favorite);

        db.set_recording_favorite(id, true)
            .expect("set favorite must work");
        assert!(find_entry(&db, id).is_favorite);

        db.set_recording_favorite(id, false)
            .expect("unset favorite must work");
        assert!(!find_entry(&db, id).is_favorite);
    }

    #[test]
    fn category_round_trips_and_blank_clears_it() {
        let (_dir, db) = open_temp_db();
        let id = insert_sample(&db, "cat.wav");

        db.set_recording_category(id, Some("  Reunión  "))
            .expect("set category must work");
        assert_eq!(find_entry(&db, id).category.as_deref(), Some("Reunión"));

        db.set_recording_category(id, Some("   "))
            .expect("blank category must work");
        assert_eq!(find_entry(&db, id).category, None);

        db.set_recording_category(id, Some("Clase"))
            .expect("set category must work");
        db.set_recording_category(id, None)
            .expect("clear category must work");
        assert_eq!(find_entry(&db, id).category, None);
    }

    #[test]
    fn set_recording_source_app_sets_changes_and_clears() {
        let (_dir, db) = open_temp_db();
        let id = insert_sample(&db, "origin.wav");
        assert_eq!(find_entry(&db, id).source_app, None);

        db.set_recording_source_app(id, Some(" Zoom "))
            .expect("set source app must work");
        assert_eq!(find_entry(&db, id).source_app.as_deref(), Some("Zoom"));

        db.set_recording_source_app(id, Some("Presencial"))
            .expect("change source app must work");
        assert_eq!(
            find_entry(&db, id).source_app.as_deref(),
            Some("Presencial")
        );

        db.set_recording_source_app(id, Some("   "))
            .expect("blank source app must work");
        assert_eq!(find_entry(&db, id).source_app, None);

        db.set_recording_source_app(id, Some("Teams")).unwrap();
        db.set_recording_source_app(id, None)
            .expect("clear source app must work");
        assert_eq!(find_entry(&db, id).source_app, None);
    }

    #[test]
    fn list_categories_is_distinct_and_sorted_case_insensitively() {
        let (_dir, db) = open_temp_db();
        let a = insert_sample(&db, "a.wav");
        let b = insert_sample(&db, "b.wav");
        let c = insert_sample(&db, "c.wav");
        let d = insert_sample(&db, "d.wav");
        let _none = insert_sample(&db, "e.wav");

        db.set_recording_category(a, Some("trabajo")).unwrap();
        db.set_recording_category(b, Some("Clase")).unwrap();
        db.set_recording_category(c, Some("trabajo")).unwrap();
        db.set_recording_category(d, Some("Personal")).unwrap();

        let categories = db.list_categories().expect("list categories must work");
        assert_eq!(categories, vec!["Clase", "Personal", "trabajo"]);
    }

    #[test]
    fn update_recording_title_round_trips_and_blank_clears_it() {
        let (_dir, db) = open_temp_db();
        let id = insert_sample(&db, "title.wav");

        db.update_recording_title(id, Some("  Reunión de diseño  "))
            .expect("rename must work");
        let entry = find_entry(&db, id);
        assert_eq!(entry.title.as_deref(), Some("Reunión de diseño"));
        assert_eq!(
            entry.tags.as_deref(),
            Some("uno, dos"),
            "tags must be untouched"
        );

        db.update_recording_title(id, Some(""))
            .expect("blank rename must work");
        assert_eq!(find_entry(&db, id).title, None);
    }
    // ── Wave 1b: segment edits and trash ────────────────────────────────────

    fn insert_with_children(db: &Database, filepath: &str) -> i64 {
        let id = db
            .insert_recording(NewRecording {
                filename: "grabacion_1.txt",
                filepath,
                created_at: "2026-01-01 10:00:00",
                duration_secs: 30.0,
                ollama_used: false,
                ollama_model: None,
                title: Some("Con hijos"),
                tags: None,
            })
            .expect("insert recording must work");
        db.insert_segment(id, 0.0, 2.0, "hola").expect("segment");
        db.insert_highlight(id, 1.0, None).expect("highlight");
        db.insert_summary(id, "executive", "resumen", None, false, None)
            .expect("summary");
        id
    }

    fn count_rows(db: &Database, table: &str, recording_id: i64) -> i64 {
        db.conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE recording_id = ?1"),
                params![recording_id],
                |row| row.get(0),
            )
            .expect("count must work")
    }

    #[test]
    fn migration_adds_edited_text_and_deleted_at_idempotently() {
        let dir = tempfile::tempdir().expect("tempdir must be created");
        let db_path = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&db_path).expect("raw open must work");
            conn.execute_batch(
                "CREATE TABLE recordings (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    filename TEXT NOT NULL,
                    filepath TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    duration_secs REAL NOT NULL DEFAULT 0.0,
                    ollama_used INTEGER NOT NULL DEFAULT 0,
                    ollama_model TEXT
                );
                CREATE TABLE transcript_segments (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    recording_id INTEGER NOT NULL,
                    start_sec REAL NOT NULL,
                    end_sec REAL NOT NULL,
                    text TEXT NOT NULL
                );
                INSERT INTO recordings (filename, filepath, created_at)
                VALUES ('old.txt', '/tmp/old.txt', '2025-01-01 00:00:00');
                INSERT INTO transcript_segments (recording_id, start_sec, end_sec, text)
                VALUES (1, 0.0, 1.0, 'texto viejo');",
            )
            .expect("legacy schema must be created");
        }

        let db = Database::open(&db_path).expect("migrating open must work");
        let entries = db.list_recordings().expect("list must work");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].deleted_at, None);
        let segments = db.get_segments_by_recording(1).expect("segments");
        assert_eq!(segments[0].edited_text, None);
        assert_eq!(segments[0].display_text(), "texto viejo");
        drop(db);

        let _again = Database::open(&db_path).expect("second open must be idempotent");
        let cols = recordings_columns(&db_path);
        assert_eq!(cols.iter().filter(|c| *c == "deleted_at").count(), 1);
    }

    #[test]
    fn foreign_keys_are_enabled_per_connection() {
        let (_dir, db) = open_temp_db();
        let enabled: i64 = db
            .conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("pragma must run");
        assert_eq!(enabled, 1);
    }

    #[test]
    fn segment_edit_keeps_original_and_can_be_restored() {
        let (_dir, db) = open_temp_db();
        let id = insert_sample(&db, "seg.txt");
        let seg = db.insert_segment(id, 1.0, 3.0, "texto original").unwrap();

        db.update_segment_text(seg, Some("texto corregido"))
            .expect("edit must work");
        let segments = db.get_segments_by_recording(id).unwrap();
        assert_eq!(segments[0].text, "texto original");
        assert_eq!(segments[0].edited_text.as_deref(), Some("texto corregido"));
        assert_eq!(segments[0].display_text(), "texto corregido");

        db.restore_segment_text(seg).expect("restore must work");
        let segments = db.get_segments_by_recording(id).unwrap();
        assert_eq!(segments[0].edited_text, None);
        assert_eq!(segments[0].display_text(), "texto original");
    }

    #[test]
    fn segment_edit_equal_to_original_or_blank_clears_the_edit() {
        let (_dir, db) = open_temp_db();
        let id = insert_sample(&db, "seg2.txt");
        let seg = db.insert_segment(id, 0.0, 1.0, "igual").unwrap();

        db.update_segment_text(seg, Some("  igual  ")).unwrap();
        assert_eq!(
            db.get_segments_by_recording(id).unwrap()[0].edited_text,
            None
        );

        db.update_segment_text(seg, Some("otro")).unwrap();
        db.update_segment_text(seg, Some("   ")).unwrap();
        assert_eq!(
            db.get_segments_by_recording(id).unwrap()[0].edited_text,
            None
        );
    }

    #[test]
    fn trash_hides_recordings_and_restore_brings_them_back() {
        let (_dir, db) = open_temp_db();
        let a = insert_sample(&db, "a.txt");
        let b = insert_sample(&db, "b.txt");
        let c = insert_sample(&db, "c.txt");

        db.move_to_trash(&[a, c]).expect("trash must work");
        let visible: Vec<i64> = db.list_recordings().unwrap().iter().map(|e| e.id).collect();
        assert_eq!(visible, vec![b]);
        let trashed = db.list_trash().expect("list trash must work");
        let mut trashed_ids: Vec<i64> = trashed.iter().map(|e| e.id).collect();
        trashed_ids.sort();
        assert_eq!(trashed_ids, vec![a, c]);
        assert!(trashed.iter().all(|e| e.deleted_at.is_some()));

        db.restore_from_trash(&[a]).expect("restore must work");
        let mut visible: Vec<i64> = db.list_recordings().unwrap().iter().map(|e| e.id).collect();
        visible.sort();
        assert_eq!(visible, vec![a, b]);
        assert_eq!(find_entry(&db, a).deleted_at, None);
        assert_eq!(db.list_trash().unwrap().len(), 1);
    }

    #[test]
    fn trash_operations_accept_empty_id_lists() {
        let (_dir, db) = open_temp_db();
        insert_sample(&db, "x.txt");
        db.move_to_trash(&[]).expect("empty trash call must work");
        db.restore_from_trash(&[])
            .expect("empty restore call must work");
        assert_eq!(db.list_recordings().unwrap().len(), 1);
    }

    #[test]
    fn trashed_categories_are_not_listed() {
        let (_dir, db) = open_temp_db();
        let a = insert_sample(&db, "a.txt");
        db.set_recording_category(a, Some("Clase")).unwrap();
        db.move_to_trash(&[a]).unwrap();
        assert!(db.list_categories().unwrap().is_empty());
    }

    #[test]
    fn delete_permanently_removes_child_rows_and_returns_files() {
        let (_dir, db) = open_temp_db();
        let id = insert_with_children(&db, "/data/grabacion_1.txt");
        let keep = insert_with_children(&db, "/data/grabacion_2.txt");
        db.move_to_trash(&[id]).unwrap();

        let files = db.delete_permanently(id).expect("purge must work");
        assert_eq!(
            files,
            vec![
                PathBuf::from("/data/grabacion_1.wav"),
                PathBuf::from("/data/grabacion_1.txt"),
            ]
        );
        for table in ["transcript_segments", "highlights", "summaries"] {
            assert_eq!(count_rows(&db, table, id), 0, "{table} rows must be gone");
            assert_eq!(
                count_rows(&db, table, keep),
                1,
                "{table} of others must stay"
            );
        }
        assert!(db.list_trash().unwrap().is_empty());
        assert_eq!(db.list_recordings().unwrap().len(), 1);
    }

    #[test]
    fn delete_permanently_of_unknown_id_returns_no_files() {
        let (_dir, db) = open_temp_db();
        assert!(db
            .delete_permanently(9999)
            .expect("must not fail")
            .is_empty());
    }

    #[test]
    fn recording_files_derive_wav_and_txt_from_the_stored_path() {
        assert_eq!(
            recording_files("/r/grabacion_5.txt"),
            vec![
                PathBuf::from("/r/grabacion_5.wav"),
                PathBuf::from("/r/grabacion_5.txt")
            ]
        );
        assert_eq!(
            recording_files("/r/legacy.wav"),
            vec![PathBuf::from("/r/legacy.wav")]
        );
        assert_eq!(
            recording_files("/r/2026-12-13_1405_k3f9x2/transcript.txt"),
            vec![
                PathBuf::from("/r/2026-12-13_1405_k3f9x2/recording.wav"),
                PathBuf::from("/r/2026-12-13_1405_k3f9x2/transcript.txt")
            ]
        );
    }

    #[test]
    fn filepath_in_use_counts_every_row_including_trashed_ones() {
        let (_dir, db) = open_temp_db();
        let id = insert_with_children(&db, "/r/2026-12-13_1405_k3f9x2/transcript.txt");
        assert!(db
            .is_filepath_in_use("/r/2026-12-13_1405_k3f9x2/transcript.txt")
            .expect("query"));
        db.move_to_trash(&[id]).expect("trash");
        assert!(db
            .is_filepath_in_use("/r/2026-12-13_1405_k3f9x2/transcript.txt")
            .expect("query"));
        db.delete_permanently(id).expect("delete");
        assert!(!db
            .is_filepath_in_use("/r/2026-12-13_1405_k3f9x2/transcript.txt")
            .expect("query"));
    }

    #[test]
    fn latest_summary_picks_the_newest_of_each_template() {
        let (_dir, db) = open_temp_db();
        let id = insert_sample(&db, "s.txt");
        db.insert_summary(id, "executive", "v1", None, false, None)
            .unwrap();
        db.insert_summary(id, "tasks", "t1", None, false, None)
            .unwrap();
        db.insert_summary(id, "executive", "v2", None, false, None)
            .unwrap();
        let all = db.get_summaries_by_recording(id).unwrap();
        assert_eq!(
            latest_summary(&all, "executive").map(|s| s.content.as_str()),
            Some("v2")
        );
        assert_eq!(
            latest_summary(&all, "tasks").map(|s| s.content.as_str()),
            Some("t1")
        );
        assert!(latest_summary(&all, "complete").is_none());
    }

    #[test]
    fn backups_are_consistent_copies_that_never_overwrite() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("recordings.db")).expect("open");
        new_recording(&db, "a.txt");
        new_recording(&db, "b.txt");
        let dest = dir.path().join("copias").join("scrivano-copia.db");
        std::fs::create_dir_all(dest.parent().expect("parent")).expect("dir");
        assert_eq!(db.backup_to(&dest).expect("backup"), 2);
        // The copy opens as a library with the same recordings.
        let restored = Database::open(&dest).expect("restore");
        assert_eq!(restored.list_recordings().expect("list").len(), 2);
        drop(restored);
        let before = std::fs::read(&dest).expect("read");
        new_recording(&db, "c.txt");
        assert!(db.backup_to(&dest).is_err(), "never overwrites");
        assert_eq!(std::fs::read(&dest).expect("read"), before);
    }

    #[test]
    fn a_backup_to_a_missing_folder_fails_without_leftovers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("recordings.db")).expect("open");
        let dest = dir.path().join("no-existe").join("copia.db");
        assert!(db.backup_to(&dest).is_err());
        assert!(!dest.exists());
    }
}

#[cfg(test)]
mod snap_path_tests {
    use super::*;
    use crate::snap_paths::SnapEnv;

    struct Fixture {
        _dir: tempfile::TempDir,
        env: SnapEnv,
        db: Database,
    }

    /// A fake home with the old revision `14` (gone) and the current `x4`.
    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let env = SnapEnv {
            real_home: home.clone(),
            name: "scrivano".into(),
            user_data: home.join("snap/scrivano/x4"),
        };
        std::fs::create_dir_all(env.user_data.join(".config")).expect("mkdir");
        let db = Database::open(&env.user_data.join(".config/r.db")).expect("open");
        Fixture { _dir: dir, env, db }
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, b"x").expect("write");
    }

    fn column(db: &Database, sql: &str) -> Vec<String> {
        let mut stmt = db.conn.prepare(sql).expect("prepare");
        let rows = stmt.query_map([], |r| r.get(0)).expect("query");
        rows.collect::<Result<Vec<String>>>().expect("rows")
    }

    #[test]
    fn stored_paths_of_an_old_revision_are_rebased_once() {
        let f = fixture();
        let old = f.env.snap_dir().join("14/Scrivano/recordings");
        let new = f.env.user_data.join("Scrivano/recordings");
        let old_s = old.to_string_lossy().into_owned();
        touch(&new.join("grabacion_1.txt"));
        touch(&new.join("sessions/s1/mic_0000.wav"));
        let id =
            f.db.insert_recording(NewRecording {
                filename: "grabacion_1.txt",
                filepath: &format!("{old_s}/grabacion_1.txt"),
                created_at: "2026-01-01 10:00:00",
                duration_secs: 1.0,
                ollama_used: false,
                ollama_model: None,
                title: None,
                tags: None,
            })
            .expect("insert");
        // The old file is missing and so is the rebased one: still rewritten.
        f.db.insert_recording(NewRecording {
            filename: "grabacion_2.txt",
            filepath: &format!("{old_s}/grabacion_2.txt"),
            created_at: "2026-01-01 10:00:00",
            duration_secs: 1.0,
            ollama_used: false,
            ollama_model: None,
            title: None,
            tags: None,
        })
        .expect("insert");
        // Outside the snap folder: untouched.
        f.db.insert_recording(NewRecording {
            filename: "fuera.txt",
            filepath: "/media/disco/fuera.txt",
            created_at: "2026-01-01 10:00:00",
            duration_secs: 1.0,
            ollama_used: false,
            ollama_model: None,
            title: None,
            tags: None,
        })
        .expect("insert");
        f.db.insert_recording_session("s1", &format!("{old_s}/sessions/s1"))
            .expect("session");
        f.db.insert_recording_chunk("s1", 0, &format!("{old_s}/sessions/s1/c0.wav"), "done")
            .expect("chunk");
        f.db.upsert_track_part(&TrackPartRow {
            session_id: "s1".into(),
            track: "mic".into(),
            part_index: 0,
            path: format!("{old_s}/sessions/s1/mic_0000.wav"),
            start_sample: 0,
            length: 10,
            sample_rate: 16_000,
            status: "complete".into(),
            hash: None,
            recording_id: Some(id),
        })
        .expect("part");
        let model_old = f.env.snap_dir().join("x3/models/m.bin");
        f.db.conn
            .execute(
                "INSERT OR REPLACE INTO user_settings (id, whisper_model_path) VALUES (1, ?1)",
                params![model_old.to_string_lossy()],
            )
            .expect("settings");

        let changed = f.db.rebase_snap_paths(&f.env).expect("rebase");
        assert_eq!(changed, 6);
        let new_s = new.to_string_lossy();
        assert_eq!(
            column(&f.db, "SELECT filepath FROM recordings ORDER BY id"),
            vec![
                format!("{new_s}/grabacion_1.txt"),
                format!("{new_s}/grabacion_2.txt"),
                "/media/disco/fuera.txt".to_string(),
            ]
        );
        assert_eq!(
            column(&f.db, "SELECT session_dir FROM recording_sessions"),
            vec![format!("{new_s}/sessions/s1")]
        );
        assert_eq!(
            column(&f.db, "SELECT chunk_path FROM recording_chunks"),
            vec![format!("{new_s}/sessions/s1/c0.wav")]
        );
        assert_eq!(
            column(&f.db, "SELECT path FROM track_parts"),
            vec![format!("{new_s}/sessions/s1/mic_0000.wav")]
        );
        assert_eq!(
            column(&f.db, "SELECT whisper_model_path FROM user_settings"),
            vec![f
                .env
                .user_data
                .join("models/m.bin")
                .to_string_lossy()
                .into_owned()]
        );
        assert_eq!(
            f.db.rebase_snap_paths(&f.env).expect("again"),
            0,
            "idempotent"
        );
    }

    #[test]
    fn a_path_whose_old_file_still_exists_is_kept_unless_the_copy_exists() {
        let f = fixture();
        let old = f.env.snap_dir().join("x3/Scrivano/a.txt");
        touch(&old);
        let insert = |path: &Path| {
            f.db.insert_recording(NewRecording {
                filename: "a.txt",
                filepath: &path.to_string_lossy(),
                created_at: "2026-01-01 10:00:00",
                duration_secs: 1.0,
                ollama_used: false,
                ollama_model: None,
                title: None,
                tags: None,
            })
            .expect("insert")
        };
        insert(&old);
        assert_eq!(f.db.rebase_snap_paths(&f.env).expect("rebase"), 0);
        touch(&f.env.user_data.join("Scrivano/a.txt"));
        assert_eq!(f.db.rebase_snap_paths(&f.env).expect("rebase"), 1);
    }

    #[test]
    fn reading_a_recording_falls_back_to_the_rebased_file() {
        let f = fixture();
        let current = f.env.user_data.join("Scrivano/a.txt");
        touch(&current);
        let old = f.env.snap_dir().join("14/Scrivano/a.txt");
        assert_eq!(
            resolve_entry_path(&old.to_string_lossy(), Some(&f.env)),
            current.to_string_lossy()
        );
        assert_eq!(resolve_entry_path("/r/a.txt", None), "/r/a.txt");
    }
}
