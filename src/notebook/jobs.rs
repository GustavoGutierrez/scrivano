//! Background jobs (spec §8 `job`): stage, input hash, version, status, progress,
//! attempts and a recoverable error, unique per recording + stage + input hash. Jobs
//! survive restarts: one that was running when the app stopped goes back to the queue
//! and runs again idempotently.

use rusqlite::{params, Connection, OptionalExtension, Result, Row};

/// Version of the processing pipeline (part of every job).
pub const PIPELINE_VERSION: i64 = 1;

/// What a job does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Speech to text from the saved audio.
    Transcribe,
    /// AI correction of the transcript segments.
    Correct,
    /// Title/tags (`kind = title`) and summaries (`executive`, `complete`).
    Summarize,
    /// Tasks, decisions and Jira drafts.
    Extract,
}

impl Stage {
    pub fn key(self) -> &'static str {
        match self {
            Stage::Transcribe => "transcribe",
            Stage::Correct => "correct",
            Stage::Summarize => "summarize",
            Stage::Extract => "extract",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Stage::Transcribe,
            Stage::Correct,
            Stage::Summarize,
            Stage::Extract,
        ]
        .into_iter()
        .find(|s| s.key() == key)
    }

    /// Lower runs first: text before AI, corrections before summaries.
    fn priority(self) -> i64 {
        match self {
            Stage::Transcribe => 0,
            Stage::Correct => 1,
            Stage::Summarize => 2,
            Stage::Extract => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub fn key(self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Done => "done",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            JobStatus::Queued,
            JobStatus::Running,
            JobStatus::Done,
            JobStatus::Failed,
            JobStatus::Cancelled,
        ]
        .into_iter()
        .find(|s| s.key() == key)
    }

    pub fn is_active(self) -> bool {
        matches!(self, JobStatus::Queued | JobStatus::Running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobEvent {
    Start,
    Succeed,
    Fail,
    Cancel,
    /// The user asks again after a failure or a cancel.
    Retry,
    /// The app stopped while the job was running.
    Interrupt,
}

/// The job state machine. `None` = the event does not apply (finished jobs are
/// immutable: new input means a new job).
pub fn next_status(status: JobStatus, event: JobEvent) -> Option<JobStatus> {
    use JobEvent::*;
    use JobStatus::*;
    match (status, event) {
        (Queued, Start) => Some(Running),
        (Queued, Cancel) | (Running, Cancel) => Some(Cancelled),
        (Running, Succeed) => Some(Done),
        (Running, Fail) => Some(Failed),
        (Running, Interrupt) => Some(Queued),
        (Failed, Retry) | (Cancelled, Retry) => Some(Queued),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobRow {
    pub id: i64,
    pub recording_id: i64,
    pub stage: Stage,
    /// Artifact kind (`executive`, `tasks`…) or `title`; `None` for text stages.
    pub kind: Option<String>,
    pub input_hash: String,
    pub version: i64,
    pub status: JobStatus,
    pub progress: i64,
    pub attempts: i64,
    pub error: Option<String>,
    pub recoverable: bool,
}

const COLUMNS: &str =
    "id, recording_id, stage, kind, input_hash, version, status, progress, attempts, error, recoverable";

fn from_row(row: &Row<'_>) -> Result<JobRow> {
    let stage: String = row.get(2)?;
    let status: String = row.get(6)?;
    Ok(JobRow {
        id: row.get(0)?,
        recording_id: row.get(1)?,
        stage: Stage::from_key(&stage).unwrap_or(Stage::Extract),
        kind: row.get(3)?,
        input_hash: row.get(4)?,
        version: row.get(5)?,
        status: JobStatus::from_key(&status).unwrap_or(JobStatus::Failed),
        progress: row.get(7)?,
        attempts: row.get(8)?,
        error: row.get(9)?,
        recoverable: row.get::<_, i64>(10)? != 0,
    })
}

/// Queues a job unless the same recording + stage + input already has one. Returns the
/// id of the job (new or existing) and whether it was created.
pub fn enqueue(
    conn: &Connection,
    recording_id: i64,
    stage: Stage,
    kind: Option<&str>,
    input_hash: &str,
) -> Result<(i64, bool)> {
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO jobs (recording_id, stage, kind, input_hash, version)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            recording_id,
            stage.key(),
            kind,
            input_hash,
            PIPELINE_VERSION
        ],
    )?;
    let id = conn.query_row(
        "SELECT id FROM jobs WHERE recording_id = ?1 AND stage = ?2 AND input_hash = ?3",
        params![recording_id, stage.key(), input_hash],
        |row| row.get(0),
    )?;
    Ok((id, inserted > 0))
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<JobRow>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM jobs WHERE id = ?1"),
        params![id],
        from_row,
    )
    .optional()
}

/// Applies `event` if the state machine allows it. Returns the new status.
pub fn apply(conn: &Connection, id: i64, event: JobEvent) -> Result<Option<JobStatus>> {
    let Some(job) = get(conn, id)? else {
        return Ok(None);
    };
    let Some(next) = next_status(job.status, event) else {
        return Ok(None);
    };
    conn.execute(
        "UPDATE jobs SET status = ?1, updated_at = CURRENT_TIMESTAMP,
                attempts = attempts + ?2,
                progress = CASE WHEN ?1 = 'done' THEN 100 WHEN ?1 = 'queued' THEN 0 ELSE progress END,
                error = CASE WHEN ?1 IN ('queued', 'running', 'done') THEN NULL ELSE error END
         WHERE id = ?3 AND status = ?4",
        params![next.key(), (event == JobEvent::Start) as i64, id, job.status.key()],
    )?;
    Ok(Some(next))
}

/// Takes the next queued job (text before AI, then oldest) and marks it running.
pub fn claim_next(conn: &Connection) -> Result<Option<JobRow>> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let mut stmt = tx.prepare(&format!(
        "SELECT {COLUMNS} FROM jobs WHERE status = 'queued' ORDER BY id"
    ))?;
    let queued: Vec<JobRow> = stmt.query_map([], from_row)?.collect::<Result<_>>()?;
    drop(stmt);
    let Some(job) = queued
        .into_iter()
        .min_by_key(|j| (j.stage.priority(), j.id))
    else {
        return Ok(None);
    };
    tx.execute(
        "UPDATE jobs SET status = 'running', attempts = attempts + 1,
                updated_at = CURRENT_TIMESTAMP, error = NULL
         WHERE id = ?1",
        params![job.id],
    )?;
    tx.commit()?;
    get(conn, job.id)
}

pub fn set_progress(conn: &Connection, id: i64, progress: i64) -> Result<()> {
    conn.execute(
        "UPDATE jobs SET progress = ?1 WHERE id = ?2 AND status = 'running'",
        params![progress.clamp(0, 100), id],
    )?;
    Ok(())
}

/// Ends a running job with a failure the user can read (and retry when recoverable).
pub fn fail(conn: &Connection, id: i64, error: &str, recoverable: bool) -> Result<()> {
    if apply(conn, id, JobEvent::Fail)?.is_some() {
        conn.execute(
            "UPDATE jobs SET error = ?1, recoverable = ?2 WHERE id = ?3",
            params![error, recoverable as i64, id],
        )?;
    }
    Ok(())
}

/// On startup: jobs left running by a crash or a quit go back to the queue.
pub fn resume_interrupted(conn: &Connection) -> Result<usize> {
    conn.execute(
        "UPDATE jobs SET status = 'queued', progress = 0, updated_at = CURRENT_TIMESTAMP
         WHERE status = 'running'",
        [],
    )
}

pub fn jobs_for_recording(conn: &Connection, recording_id: i64) -> Result<Vec<JobRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM jobs WHERE recording_id = ?1 ORDER BY id"
    ))?;
    let rows = stmt.query_map(params![recording_id], from_row)?;
    rows.collect()
}

/// Newest job of a stage (and kind) for a recording.
pub fn latest(
    conn: &Connection,
    recording_id: i64,
    stage: Stage,
    kind: Option<&str>,
) -> Result<Option<JobRow>> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM jobs WHERE recording_id = ?1 AND stage = ?2 AND kind IS ?3
             ORDER BY id DESC LIMIT 1"
        ),
        params![recording_id, stage.key(), kind],
        from_row,
    )
    .optional()
}

/// Recordings with queued or running jobs.
pub fn active_recordings(conn: &Connection) -> Result<Vec<i64>> {
    let mut stmt = conn
        .prepare("SELECT DISTINCT recording_id FROM jobs WHERE status IN ('queued', 'running')")?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;

    fn db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        (dir, db)
    }

    #[test]
    fn the_state_machine_only_allows_meaningful_transitions() {
        use JobEvent::*;
        use JobStatus::*;
        assert_eq!(next_status(Queued, Start), Some(Running));
        assert_eq!(next_status(Running, Succeed), Some(Done));
        assert_eq!(next_status(Running, Fail), Some(Failed));
        assert_eq!(next_status(Running, Interrupt), Some(Queued));
        assert_eq!(next_status(Failed, Retry), Some(Queued));
        assert_eq!(next_status(Cancelled, Retry), Some(Queued));
        assert_eq!(next_status(Queued, Cancel), Some(Cancelled));
        assert_eq!(next_status(Done, Retry), None, "done is final");
        assert_eq!(next_status(Done, Cancel), None);
        assert_eq!(next_status(Queued, Succeed), None, "must start first");
        assert_eq!(next_status(Failed, Start), None, "retry first");
    }

    #[test]
    fn jobs_are_unique_per_recording_stage_and_input() {
        let (_d, db) = db();
        let (a, created) = enqueue(db.conn(), 1, Stage::Transcribe, None, "h1").expect("q");
        assert!(created);
        let (b, created) = enqueue(db.conn(), 1, Stage::Transcribe, None, "h1").expect("q");
        assert!(!created);
        assert_eq!(a, b);
        let (c, _) = enqueue(db.conn(), 1, Stage::Transcribe, None, "h2").expect("q");
        assert_ne!(a, c, "new input, new job");
        let (d, _) = enqueue(db.conn(), 2, Stage::Transcribe, None, "h1").expect("q");
        assert_ne!(a, d);
    }

    #[test]
    fn text_jobs_run_before_ai_jobs_and_attempts_are_counted() {
        let (_d, db) = db();
        enqueue(db.conn(), 1, Stage::Extract, Some("tasks"), "e").expect("q");
        enqueue(db.conn(), 2, Stage::Transcribe, None, "t").expect("q");
        let first = claim_next(db.conn()).expect("claim").expect("job");
        assert_eq!(first.stage, Stage::Transcribe);
        assert_eq!(first.status, JobStatus::Running);
        assert_eq!(first.attempts, 1);
        let second = claim_next(db.conn()).expect("claim").expect("job");
        assert_eq!(second.kind.as_deref(), Some("tasks"));
        assert!(claim_next(db.conn()).expect("claim").is_none());
    }

    #[test]
    fn interrupted_jobs_resume_and_failures_can_be_retried() {
        let (_d, db) = db();
        let (id, _) = enqueue(db.conn(), 1, Stage::Transcribe, None, "t").expect("q");
        claim_next(db.conn()).expect("claim");
        set_progress(db.conn(), id, 40).expect("progress");
        // The app quits here.
        assert_eq!(resume_interrupted(db.conn()).expect("resume"), 1);
        let job = get(db.conn(), id).expect("get").expect("row");
        assert_eq!((job.status, job.progress), (JobStatus::Queued, 0));
        claim_next(db.conn()).expect("claim");
        fail(db.conn(), id, "Falta el modelo", true).expect("fail");
        let failed = get(db.conn(), id).expect("get").expect("row");
        assert_eq!(failed.status, JobStatus::Failed);
        assert_eq!(failed.error.as_deref(), Some("Falta el modelo"));
        assert_eq!(failed.attempts, 2);
        assert_eq!(
            apply(db.conn(), id, JobEvent::Retry).expect("retry"),
            Some(JobStatus::Queued)
        );
        let retried = get(db.conn(), id).expect("get").expect("row");
        assert_eq!(retried.error, None);
        assert_eq!(active_recordings(db.conn()).expect("active"), vec![1]);
        claim_next(db.conn()).expect("claim");
        apply(db.conn(), id, JobEvent::Succeed).expect("done");
        assert_eq!(apply(db.conn(), id, JobEvent::Retry).expect("noop"), None);
        assert!(active_recordings(db.conn()).expect("active").is_empty());
        assert_eq!(
            latest(db.conn(), 1, Stage::Transcribe, None)
                .expect("latest")
                .expect("row")
                .status,
            JobStatus::Done
        );
    }
}
