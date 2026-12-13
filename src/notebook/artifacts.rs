//! Stored AI results with versions (`artifacts`) and the human state of tasks
//! (`actions`). A new result never deletes an older one: it becomes the next revision
//! of its kind. Editing the transcript marks results made from an older text as stale
//! (see `database::bump_revision`); they stay visible as "Desactualizado".

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension, Result, Row};
use serde_json::Value;

use super::dates::{resolve, DueDate};
use super::model::{ArtifactKind, TaskStatus, Tasks};
use super::text::normalize_for_match;
use crate::library_index::parse_created_at;

#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactRow {
    pub id: i64,
    pub recording_id: Option<i64>,
    pub project: Option<String>,
    /// 1, 2, 3… per recording (or project) and kind.
    pub revision: i64,
    pub kind: ArtifactKind,
    pub json: Value,
    /// `false` for an invalid draft (shown as such, never acted upon).
    pub valid: bool,
    pub issues: Vec<String>,
    pub warnings: Vec<String>,
    pub model: String,
    pub template_version: i64,
    pub transcript_revision: i64,
    pub stale: bool,
    pub job_id: Option<i64>,
    pub created_at: String,
}

/// What to store.
#[derive(Debug, Clone)]
pub struct NewArtifact<'a> {
    pub recording_id: Option<i64>,
    pub project: Option<&'a str>,
    pub kind: ArtifactKind,
    pub json: &'a Value,
    pub valid: bool,
    pub issues: &'a [String],
    pub warnings: &'a [String],
    pub model: &'a str,
    /// Template version of the prompt that produced it (see `prompts`).
    pub template_version: i64,
    pub transcript_revision: i64,
    pub job_id: Option<i64>,
}

const COLUMNS: &str = "id, recording_id, project, revision, kind, json, valid, error, warnings, \
                       model, template_version, transcript_revision, stale, job_id, created_at";

fn lines(text: Option<String>) -> Vec<String> {
    text.map(|t| {
        t.lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

fn from_row(row: &Row<'_>) -> Result<ArtifactRow> {
    let kind: String = row.get(4)?;
    let json: String = row.get(5)?;
    Ok(ArtifactRow {
        id: row.get(0)?,
        recording_id: row.get(1)?,
        project: row.get(2)?,
        revision: row.get(3)?,
        kind: ArtifactKind::from_key(&kind).unwrap_or(ArtifactKind::Executive),
        json: serde_json::from_str(&json).unwrap_or(Value::Null),
        valid: row.get::<_, i64>(6)? != 0,
        issues: lines(row.get(7)?),
        warnings: lines(row.get(8)?),
        model: row.get(9)?,
        template_version: row.get(10)?,
        transcript_revision: row.get(11)?,
        stale: row.get::<_, i64>(12)? != 0,
        job_id: row.get(13)?,
        created_at: row.get(14)?,
    })
}

/// Stores a new version. For valid task lists, every task also gets a human-state row
/// (`sugerida`) with its date resolved against the meeting's local day.
pub fn insert(conn: &Connection, new: &NewArtifact<'_>) -> Result<i64> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)?;
    let revision: i64 = tx.query_row(
        "SELECT COALESCE(MAX(revision), 0) + 1 FROM artifacts
         WHERE kind = ?1 AND recording_id IS ?2 AND project IS ?3",
        params![new.kind.key(), new.recording_id, new.project],
        |row| row.get(0),
    )?;
    let current_revision: i64 = match new.recording_id {
        Some(id) => tx
            .query_row(
                "SELECT transcript_revision FROM recordings WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0),
        None => 0,
    };
    tx.execute(
        "INSERT INTO artifacts (recording_id, project, revision, kind, json, valid, error,
                                warnings, model, template_version, transcript_revision, stale,
                                job_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            new.recording_id,
            new.project,
            revision,
            new.kind.key(),
            new.json.to_string(),
            new.valid as i64,
            (!new.issues.is_empty()).then(|| new.issues.join("\n")),
            (!new.warnings.is_empty()).then(|| new.warnings.join("\n")),
            new.model,
            new.template_version,
            new.transcript_revision,
            (new.transcript_revision < current_revision) as i64,
            new.job_id,
        ],
    )?;
    let id = tx.last_insert_rowid();
    if let (ArtifactKind::Tasks, true, Some(recording_id)) = (new.kind, new.valid, new.recording_id)
    {
        let meeting_day = meeting_day(&tx, recording_id)?;
        if let Ok(tasks) = serde_json::from_value::<Tasks>(new.json.clone()) {
            for (index, task) in tasks.tasks.iter().enumerate() {
                let due_date =
                    task.due_text.as_deref().zip(meeting_day).and_then(
                        |(text, day)| match resolve(text, day) {
                            DueDate::Date(date) => Some(date.to_string()),
                            _ => None,
                        },
                    );
                tx.execute(
                    "INSERT INTO actions (recording_id, artifact_id, item_index, title, owner,
                                          due_text, due_date, status, segment_ids, quote)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'sugerida', ?8, ?9)",
                    params![
                        recording_id,
                        id,
                        index as i64,
                        task.title,
                        task.owner,
                        task.due_text,
                        due_date,
                        serde_json::to_string(&task.segment_ids).unwrap_or_default(),
                        task.quote,
                    ],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(id)
}

fn meeting_day(conn: &Connection, recording_id: i64) -> Result<Option<NaiveDate>> {
    let created: Option<String> = conn
        .query_row(
            "SELECT created_at FROM recordings WHERE id = ?1",
            params![recording_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(created
        .and_then(|c| parse_created_at(&c))
        .map(|dt| dt.date()))
}

/// Newest version of `kind` for a recording.
pub fn latest(
    conn: &Connection,
    recording_id: i64,
    kind: ArtifactKind,
) -> Result<Option<ArtifactRow>> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM artifacts WHERE recording_id = ?1 AND kind = ?2
             ORDER BY revision DESC LIMIT 1"
        ),
        params![recording_id, kind.key()],
        from_row,
    )
    .optional()
}

/// Every version of `kind` for a recording, newest first ("Ver versiones").
pub fn versions(
    conn: &Connection,
    recording_id: i64,
    kind: ArtifactKind,
) -> Result<Vec<ArtifactRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM artifacts WHERE recording_id = ?1 AND kind = ?2
         ORDER BY revision DESC"
    ))?;
    let rows = stmt.query_map(params![recording_id, kind.key()], from_row)?;
    rows.collect()
}

/// Newest version of `kind` for a project (follow-up agendas).
pub fn latest_for_project(
    conn: &Connection,
    project: &str,
    kind: ArtifactKind,
) -> Result<Option<ArtifactRow>> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM artifacts WHERE project = ?1 AND kind = ?2
             ORDER BY revision DESC LIMIT 1"
        ),
        params![project, kind.key()],
        from_row,
    )
    .optional()
}

/// The artifact a job already stored (resuming a job never stores it twice).
pub fn by_job(conn: &Connection, job_id: i64) -> Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM artifacts WHERE job_id = ?1",
        params![job_id],
        |row| row.get(0),
    )
    .optional()
}

// ── Tasks with human state ────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct ActionRow {
    pub id: i64,
    pub recording_id: i64,
    pub artifact_id: i64,
    pub title: String,
    pub owner: Option<String>,
    pub due_text: Option<String>,
    pub due_date: Option<NaiveDate>,
    pub status: TaskStatus,
    pub segment_ids: Vec<i64>,
    pub quote: String,
}

fn action_from_row(row: &Row<'_>) -> Result<ActionRow> {
    let status: String = row.get(7)?;
    let ids: String = row.get(8)?;
    let due: Option<String> = row.get(6)?;
    Ok(ActionRow {
        id: row.get(0)?,
        recording_id: row.get(1)?,
        artifact_id: row.get(2)?,
        title: row.get(3)?,
        owner: row.get(4)?,
        due_text: row.get(5)?,
        due_date: due.and_then(|d| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok()),
        status: TaskStatus::from_key(&status).unwrap_or(TaskStatus::Sugerida),
        segment_ids: serde_json::from_str(&ids).unwrap_or_default(),
        quote: row.get(9)?,
    })
}

const ACTION_COLUMNS: &str =
    "id, recording_id, artifact_id, title, owner, due_text, due_date, status, segment_ids, quote";

/// Tasks of a recording: those of the newest valid task list, plus tasks confirmed on
/// older versions that the newest list does not repeat (confirmations survive
/// regenerating; nothing is closed or merged because two titles look alike —
/// only identical titles are treated as the same task).
pub fn actions_for_recording(conn: &Connection, recording_id: i64) -> Result<Vec<ActionRow>> {
    let latest_valid: Option<i64> = conn
        .query_row(
            "SELECT id FROM artifacts WHERE recording_id = ?1 AND kind = 'tasks' AND valid = 1
             ORDER BY revision DESC LIMIT 1",
            params![recording_id],
            |row| row.get(0),
        )
        .optional()?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {ACTION_COLUMNS} FROM actions WHERE recording_id = ?1
         ORDER BY artifact_id DESC, item_index"
    ))?;
    let all: Vec<ActionRow> = stmt
        .query_map(params![recording_id], action_from_row)?
        .collect::<Result<_>>()?;
    let mut current: Vec<ActionRow> = all
        .iter()
        .filter(|a| Some(a.artifact_id) == latest_valid)
        .cloned()
        .collect();
    for older in all.iter().filter(|a| Some(a.artifact_id) != latest_valid) {
        if !older.status.is_confirmed() {
            continue;
        }
        let key = normalize_for_match(&older.title);
        if let Some(same) = current
            .iter_mut()
            .find(|c| normalize_for_match(&c.title) == key && c.status == TaskStatus::Sugerida)
        {
            // The same task suggested again: keep the person's decision on it.
            same.status = older.status;
            continue;
        }
        if !current.iter().any(|c| normalize_for_match(&c.title) == key) {
            current.push(older.clone());
        }
    }
    Ok(current)
}

/// Confirmed tasks still pending across recordings (`aceptada`), oldest meeting first.
pub fn pending_confirmed(conn: &Connection, recording_ids: &[i64]) -> Result<Vec<ActionRow>> {
    let mut out = Vec::new();
    for id in recording_ids {
        out.extend(
            actions_for_recording(conn, *id)?
                .into_iter()
                .filter(|a| a.status == TaskStatus::Aceptada),
        );
    }
    Ok(out)
}

pub fn set_action_status(conn: &Connection, action_id: i64, status: TaskStatus) -> Result<()> {
    conn.execute(
        "UPDATE actions SET status = ?1, updated_at = datetime('now', 'localtime') WHERE id = ?2",
        params![status.key(), action_id],
    )?;
    Ok(())
}

/// Changes owner and due text of a task; the date is resolved again from the text.
pub fn set_action_details(
    conn: &Connection,
    action_id: i64,
    owner: Option<&str>,
    due_text: Option<&str>,
) -> Result<()> {
    let clean = |v: Option<&str>| {
        v.map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let (owner, due_text) = (clean(owner), clean(due_text));
    let recording_id: i64 = conn.query_row(
        "SELECT recording_id FROM actions WHERE id = ?1",
        params![action_id],
        |row| row.get(0),
    )?;
    let due_date = due_text
        .as_deref()
        .zip(meeting_day(conn, recording_id)?)
        .and_then(|(text, day)| match resolve(text, day) {
            DueDate::Date(d) => Some(d.to_string()),
            _ => None,
        });
    conn.execute(
        "UPDATE actions SET owner = ?1, due_text = ?2, due_date = ?3,
                updated_at = datetime('now', 'localtime')
         WHERE id = ?4",
        params![owner, due_text, due_date, action_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Database, NewRecording};
    use serde_json::json;

    fn setup() -> (tempfile::TempDir, Database, i64) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        let id = db
            .insert_recording(NewRecording {
                filename: "a.txt",
                filepath: "/r/a.txt",
                created_at: "2026-10-20 10:00:00",
                duration_secs: 60.0,
                ollama_used: false,
                ollama_model: None,
                title: None,
                tags: None,
            })
            .expect("recording");
        (dir, db, id)
    }

    fn tasks_json(titles: &[(&str, Option<&str>)]) -> Value {
        json!({"tasks": titles.iter().map(|(t, due)| json!({
            "title": t, "owner": "Laura", "due_text": due, "segment_ids": [1], "quote": "q"
        })).collect::<Vec<_>>()})
    }

    fn store(db: &Database, rid: i64, kind: ArtifactKind, json: &Value, valid: bool) -> i64 {
        insert(
            db.conn(),
            &NewArtifact {
                recording_id: Some(rid),
                project: None,
                kind,
                json,
                valid,
                issues: &[],
                warnings: &[],
                model: "qwen3.5:2b",
                template_version: 1,
                transcript_revision: db.transcript_revision(rid).expect("rev"),
                job_id: None,
            },
        )
        .expect("insert")
    }

    #[test]
    fn versions_accumulate_and_editing_marks_them_stale_without_deleting() {
        let (_d, db, rid) = setup();
        let seg = db.insert_segment(rid, 0.0, 1.0, "hola").expect("seg");
        let exec = json!({"objective": null, "points": [], "agreements": [], "risks": [], "next_step": null});
        store(&db, rid, ArtifactKind::Executive, &exec, true);
        assert!(
            !latest(db.conn(), rid, ArtifactKind::Executive)
                .expect("q")
                .expect("row")
                .stale
        );
        db.update_segment_text(seg, Some("hola a todos"))
            .expect("edit");
        let old = latest(db.conn(), rid, ArtifactKind::Executive)
            .expect("q")
            .expect("row");
        assert!(old.stale, "made from an older text");
        store(&db, rid, ArtifactKind::Executive, &exec, true);
        let all = versions(db.conn(), rid, ArtifactKind::Executive).expect("versions");
        assert_eq!(
            all.iter().map(|a| a.revision).collect::<Vec<_>>(),
            vec![2, 1]
        );
        assert!(!all[0].stale && all[1].stale);
        assert_eq!(all[0].model, "qwen3.5:2b");
        assert_eq!(all[0].template_version, 1);
        // Editing back and forth never deletes versions.
        db.restore_segment_text(seg).expect("restore");
        assert_eq!(
            versions(db.conn(), rid, ArtifactKind::Executive)
                .expect("v")
                .len(),
            2
        );
    }

    #[test]
    fn task_lists_create_suggested_actions_with_resolved_dates() {
        let (_d, db, rid) = setup();
        store(
            &db,
            rid,
            ArtifactKind::Tasks,
            &tasks_json(&[
                ("Preparar la etiqueta", Some("el viernes")),
                ("Revisar notas", Some("la semana que viene")),
            ]),
            true,
        );
        let actions = actions_for_recording(db.conn(), rid).expect("actions");
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].status, TaskStatus::Sugerida);
        assert_eq!(actions[0].due_date, NaiveDate::from_ymd_opt(2026, 10, 23));
        assert_eq!(
            actions[1].due_date, None,
            "ambiguous dates keep only the text"
        );
        assert_eq!(actions[1].due_text.as_deref(), Some("la semana que viene"));
    }

    #[test]
    fn invalid_drafts_create_no_actions() {
        let (_d, db, rid) = setup();
        store(
            &db,
            rid,
            ArtifactKind::Tasks,
            &tasks_json(&[("X", None)]),
            false,
        );
        assert!(actions_for_recording(db.conn(), rid).expect("a").is_empty());
    }

    #[test]
    fn confirmations_survive_regenerating_and_nothing_is_closed_by_similarity() {
        let (_d, db, rid) = setup();
        store(
            &db,
            rid,
            ArtifactKind::Tasks,
            &tasks_json(&[("Preparar la etiqueta", None), ("Enviar acta", None)]),
            true,
        );
        let first = actions_for_recording(db.conn(), rid).expect("a");
        set_action_status(db.conn(), first[0].id, TaskStatus::Aceptada).expect("accept");
        set_action_status(db.conn(), first[1].id, TaskStatus::Hecha).expect("done");
        store(
            &db,
            rid,
            ArtifactKind::Tasks,
            &tasks_json(&[
                ("Preparar la etiqueta", None),
                ("Enviar el acta revisada", None),
            ]),
            true,
        );
        let now = actions_for_recording(db.conn(), rid).expect("a");
        assert_eq!(now.len(), 3);
        assert_eq!(
            now[0].status,
            TaskStatus::Aceptada,
            "same task, decision kept"
        );
        assert_eq!(now[1].title, "Enviar el acta revisada");
        assert_eq!(
            now[1].status,
            TaskStatus::Sugerida,
            "similar is not the same"
        );
        assert_eq!(now[2].title, "Enviar acta");
        assert_eq!(pending_confirmed(db.conn(), &[rid]).expect("p").len(), 1);
    }

    #[test]
    fn editing_owner_and_due_resolves_the_date_again() {
        let (_d, db, rid) = setup();
        store(
            &db,
            rid,
            ArtifactKind::Tasks,
            &tasks_json(&[("Preparar", None)]),
            true,
        );
        let action = &actions_for_recording(db.conn(), rid).expect("a")[0];
        set_action_details(db.conn(), action.id, Some(" Ana "), Some("mañana")).expect("edit");
        let edited = &actions_for_recording(db.conn(), rid).expect("a")[0];
        assert_eq!(edited.owner.as_deref(), Some("Ana"));
        assert_eq!(edited.due_date, NaiveDate::from_ymd_opt(2026, 10, 21));
        set_action_details(db.conn(), action.id, None, Some("  ")).expect("clear");
        let cleared = &actions_for_recording(db.conn(), rid).expect("a")[0];
        assert_eq!((cleared.owner.clone(), cleared.due_date), (None, None));
    }

    #[test]
    fn a_job_finds_the_artifact_it_already_stored() {
        let (_d, db, rid) = setup();
        let json = json!({"decisions": []});
        let id = insert(
            db.conn(),
            &NewArtifact {
                recording_id: Some(rid),
                project: None,
                kind: ArtifactKind::Decisions,
                json: &json,
                valid: true,
                issues: &[],
                warnings: &["nota".to_string()],
                model: "m",
                template_version: 1,
                transcript_revision: 0,
                job_id: Some(42),
            },
        )
        .expect("insert");
        assert_eq!(by_job(db.conn(), 42).expect("q"), Some(id));
        assert_eq!(by_job(db.conn(), 43).expect("q"), None);
        let row = latest(db.conn(), rid, ArtifactKind::Decisions)
            .expect("q")
            .expect("row");
        assert_eq!(row.warnings, vec!["nota".to_string()]);
    }
}
