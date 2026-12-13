//! "Preparar seguimiento" (spec §7 "Seguimiento", §9 P2): for one project (category),
//! the confirmed tasks still pending across its meetings, decisions that changed later
//! and proposals still open, turned into an agenda draft. The draft is built from stored
//! data only — no task is ever closed because two sentences look alike.

use rusqlite::{Connection, Result};
use serde::{Deserialize, Serialize};

use super::artifacts::{self, ActionRow};
use super::model::{ArtifactKind, Complete, DecisionItem, DecisionState, Decisions};
use super::search::{recordings_in_scope, Scope};
use crate::database::Database;
use crate::library_index::display_title;

/// Where an agenda item comes from (to open the meeting at the evidence).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub recording_id: i64,
    pub recording_title: String,
    pub created_at: String,
    pub segment_id: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    PendingTask,
    ChangedDecision,
    OpenProposal,
    OpenQuestion,
}

impl ItemKind {
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::PendingTask => tr!(es: "Tareas pendientes", en: "Pending tasks"),
            ItemKind::ChangedDecision => {
                tr!(es: "Decisiones que cambiaron", en: "Decisions that changed")
            }
            ItemKind::OpenProposal => tr!(es: "Propuestas sin decidir", en: "Undecided proposals"),
            ItemKind::OpenQuestion => tr!(es: "Preguntas abiertas", en: "Open questions"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgendaItem {
    pub kind: ItemKind,
    pub topic: String,
    pub detail: Option<String>,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Agenda {
    pub project: String,
    pub meetings: usize,
    pub items: Vec<AgendaItem>,
}

/// Meeting of the project, oldest first.
struct Meeting {
    id: i64,
    title: String,
    created_at: String,
}

fn meetings(db: &Database, project: &str) -> Result<Vec<Meeting>> {
    let ids = recordings_in_scope(db.conn(), &Scope::Project(project.to_string()))?;
    let mut out = Vec::new();
    for id in ids {
        if let Some(entry) = db.get_recording(id)? {
            out.push(Meeting {
                id,
                title: display_title(&entry).to_string(),
                created_at: entry.created_at.clone(),
            });
        }
    }
    out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    Ok(out)
}

fn source(meeting: &Meeting, segment_id: Option<i64>) -> Source {
    Source {
        recording_id: meeting.id,
        recording_title: meeting.title.clone(),
        created_at: meeting.created_at.clone(),
        segment_id,
    }
}

fn valid_decisions(conn: &Connection, recording_id: i64) -> Result<Vec<DecisionItem>> {
    Ok(
        artifacts::latest(conn, recording_id, ArtifactKind::Decisions)?
            .filter(|a| a.valid)
            .and_then(|a| serde_json::from_value::<Decisions>(a.json).ok())
            .map(|d| d.decisions)
            .unwrap_or_default(),
    )
}

fn task_detail(task: &ActionRow) -> Option<String> {
    let parts: Vec<String> = [
        task.owner.clone(),
        task.due_text
            .clone()
            .map(|d| trf!(es: "fecha dicha: {d}", en: "date said: {d}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Builds the agenda draft of `project`.
pub fn prepare(db: &Database, project: &str) -> Result<Agenda> {
    let meetings = meetings(db, project)?;
    let conn = db.conn();
    let mut items = Vec::new();
    for meeting in &meetings {
        for task in artifacts::pending_confirmed(conn, &[meeting.id])? {
            items.push(AgendaItem {
                kind: ItemKind::PendingTask,
                topic: task.title.clone(),
                detail: task_detail(&task),
                source: source(meeting, task.segment_ids.first().copied()),
            });
        }
    }
    for (index, meeting) in meetings.iter().enumerate() {
        let is_last = index + 1 == meetings.len();
        for decision in valid_decisions(conn, meeting.id)? {
            let evidence = decision.segment_ids.first().copied();
            match decision.state {
                DecisionState::Reemplazada | DecisionState::Descartada => items.push(AgendaItem {
                    kind: ItemKind::ChangedDecision,
                    topic: decision.text.clone(),
                    detail: Some(match (&decision.replaces, decision.state) {
                        (Some(old), _) => trf!(es: "Reemplaza: {old}", en: "Replaces: {old}"),
                        (None, DecisionState::Descartada) => {
                            tr!(es: "Se descartó", en: "Discarded").to_string()
                        }
                        _ => tr!(
                            es: "Cambió respecto a una reunión anterior",
                            en: "Changed since an earlier meeting"
                        )
                        .to_string(),
                    }),
                    source: source(meeting, evidence),
                }),
                // Proposals of the latest meeting are still open by definition.
                DecisionState::Propuesta if is_last => items.push(AgendaItem {
                    kind: ItemKind::OpenProposal,
                    topic: decision.text.clone(),
                    detail: (!decision.reasons.is_empty()).then(|| decision.reasons.join("; ")),
                    source: source(meeting, evidence),
                }),
                _ => {}
            }
        }
    }
    if let Some(last) = meetings.last() {
        let complete = artifacts::latest(conn, last.id, ArtifactKind::Complete)?
            .filter(|a| a.valid)
            .and_then(|a| serde_json::from_value::<Complete>(a.json).ok());
        for chapter in complete.map(|c| c.chapters).unwrap_or_default() {
            for question in chapter.open_questions {
                items.push(AgendaItem {
                    kind: ItemKind::OpenQuestion,
                    topic: question,
                    detail: Some(chapter.title.clone()),
                    source: source(last, Some(chapter.start_segment_id)),
                });
            }
        }
    }
    Ok(Agenda {
        project: project.to_string(),
        meetings: meetings.len(),
        items,
    })
}

/// The agenda as Markdown (copy / export).
pub fn to_markdown(agenda: &Agenda) -> String {
    let project = &agenda.project;
    let count = agenda.meetings;
    let reviewed = trn!(
        count,
        es: ["{count} reunión revisada", "{count} reuniones revisadas"],
        en: ["{count} meeting reviewed", "{count} meetings reviewed"]
    );
    let mut out = trf!(
        es: "# Seguimiento · {project}\n\n_{reviewed}. Borrador: revísalo antes de enviarlo._\n",
        en: "# Follow-up · {project}\n\n_{reviewed}. Draft: review it before sending._\n"
    );
    for kind in [
        ItemKind::PendingTask,
        ItemKind::ChangedDecision,
        ItemKind::OpenProposal,
        ItemKind::OpenQuestion,
    ] {
        let items: Vec<&AgendaItem> = agenda.items.iter().filter(|i| i.kind == kind).collect();
        if items.is_empty() {
            continue;
        }
        out.push_str(&format!("\n## {}\n\n", kind.label()));
        for item in items {
            out.push_str(&format!("- [ ] {}", item.topic));
            if let Some(detail) = &item.detail {
                out.push_str(&format!(" ({detail})"));
            }
            out.push_str(&format!(" — {}\n", item.source.recording_title));
        }
    }
    if agenda.items.is_empty() {
        out.push_str(tr!(
            es: "\nNo hay tareas confirmadas pendientes ni decisiones abiertas.\n",
            en: "\nNo pending confirmed tasks or open decisions.\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::NewRecording;
    use crate::notebook::artifacts::{set_action_status, NewArtifact};
    use crate::notebook::model::TaskStatus;
    use serde_json::json;

    fn meeting(db: &Database, title: &str, day: &str, project: &str) -> i64 {
        let id = db
            .insert_recording(NewRecording {
                filename: "a.txt",
                filepath: "/r/a.txt",
                created_at: &format!("2026-10-{day} 10:00:00"),
                duration_secs: 60.0,
                ollama_used: false,
                ollama_model: None,
                title: Some(title),
                tags: None,
            })
            .expect("recording");
        db.set_recording_category(id, Some(project))
            .expect("category");
        id
    }

    fn store(db: &Database, rid: i64, kind: ArtifactKind, json: serde_json::Value) {
        artifacts::insert(
            db.conn(),
            &NewArtifact {
                recording_id: Some(rid),
                project: None,
                kind,
                json: &json,
                valid: true,
                issues: &[],
                warnings: &[],
                model: "m",
                template_version: 1,
                transcript_revision: 0,
                job_id: None,
            },
        )
        .expect("store");
    }

    fn decision(text: &str, state: &str, replaces: Option<&str>) -> serde_json::Value {
        json!({"text": text, "state": state, "reasons": [], "replaces": replaces, "segment_ids": [1], "quote": "q"})
    }

    #[test]
    fn agenda_lists_confirmed_pending_tasks_changed_decisions_and_open_items() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        let first = meeting(&db, "Sprint 1", "13", "Alfa");
        let second = meeting(&db, "Sprint 2", "20", "Alfa");
        let other = meeting(&db, "Beta", "20", "Beta");
        store(
            &db,
            first,
            ArtifactKind::Tasks,
            json!({"tasks": [
                {"title": "Preparar la etiqueta", "owner": "Laura", "due_text": "el viernes", "segment_ids": [1], "quote": "q"},
                {"title": "Enviar acta", "owner": null, "due_text": null, "segment_ids": [2], "quote": "q"},
                {"title": "Idea suelta", "owner": null, "due_text": null, "segment_ids": [3], "quote": "q"}
            ]}),
        );
        let actions = artifacts::actions_for_recording(db.conn(), first).expect("a");
        set_action_status(db.conn(), actions[0].id, TaskStatus::Aceptada).expect("ok");
        set_action_status(db.conn(), actions[1].id, TaskStatus::Hecha).expect("ok");
        store(
            &db,
            first,
            ArtifactKind::Decisions,
            json!({"decisions": [decision("Publicar el viernes", "confirmada", None), decision("Usar otro color", "propuesta", None)]}),
        );
        store(
            &db,
            second,
            ArtifactKind::Decisions,
            json!({"decisions": [
                decision("Publicar el lunes", "reemplazada", Some("Publicar el viernes")),
                decision("Cambiar el logo", "propuesta", None)
            ]}),
        );
        store(
            &db,
            second,
            ArtifactKind::Complete,
            json!({"chapters": [{"title": "Logo", "start_segment_id": 4, "end_segment_id": 6, "discussion": "", "alternatives": [], "agreements": [], "open_questions": ["¿Quién aprueba el logo?"]}]}),
        );
        store(
            &db,
            other,
            ArtifactKind::Tasks,
            json!({"tasks": [{"title": "Tarea de Beta", "owner": null, "due_text": null, "segment_ids": [1], "quote": "q"}]}),
        );
        let beta_actions = artifacts::actions_for_recording(db.conn(), other).expect("a");
        set_action_status(db.conn(), beta_actions[0].id, TaskStatus::Aceptada).expect("ok");

        let agenda = prepare(&db, "alfa").expect("agenda");
        assert_eq!(agenda.meetings, 2);
        let topics: Vec<(ItemKind, &str)> = agenda
            .items
            .iter()
            .map(|i| (i.kind, i.topic.as_str()))
            .collect();
        assert_eq!(
            topics,
            vec![
                (ItemKind::PendingTask, "Preparar la etiqueta"),
                (ItemKind::ChangedDecision, "Publicar el lunes"),
                (ItemKind::OpenProposal, "Cambiar el logo"),
                (ItemKind::OpenQuestion, "¿Quién aprueba el logo?"),
            ],
            "done and suggested tasks, old proposals and other projects are left out"
        );
        assert_eq!(
            agenda.items[0].detail.as_deref(),
            Some("Laura · fecha dicha: el viernes")
        );
        assert_eq!(
            agenda.items[1].detail.as_deref(),
            Some("Reemplaza: Publicar el viernes")
        );
        let md = to_markdown(&agenda);
        assert!(md.contains("## Tareas pendientes\n\n- [ ] Preparar la etiqueta"));
        assert!(md.contains("— Sprint 2"));
        assert!(!md.contains("Beta"));
    }

    #[test]
    fn markdown_follows_the_interface_language() {
        use crate::i18n::{with_lang, Lang};
        let agenda = Agenda {
            project: "Beta".into(),
            meetings: 1,
            items: Vec::new(),
        };
        let md = with_lang(Lang::En, || to_markdown(&agenda));
        assert!(md.starts_with("# Follow-up · Beta\n\n_1 meeting reviewed. Draft:"));
        assert!(md.contains("No pending confirmed tasks or open decisions."));
        let es = with_lang(Lang::Es, || {
            to_markdown(&Agenda {
                meetings: 2,
                ..agenda.clone()
            })
        });
        assert!(es.contains("_2 reuniones revisadas. Borrador:"));
    }
}
