//! Structured AI outputs (spec §7 "Productos de IA"): serde types, the JSON schema sent
//! to Ollama in `format` for each kind, and the version of each template.
//!
//! Every claim carries `segment_ids` (ids we sent) and a literal `quote`; links to the
//! audio are always built from the segment times stored in SQLite, never from times the
//! model could invent.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Kind of a stored AI result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    Executive,
    Complete,
    Tasks,
    Decisions,
    Jira,
    Followup,
}

impl ArtifactKind {
    pub const PER_RECORDING: [ArtifactKind; 5] = [
        ArtifactKind::Executive,
        ArtifactKind::Complete,
        ArtifactKind::Tasks,
        ArtifactKind::Decisions,
        ArtifactKind::Jira,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ArtifactKind::Executive => "executive",
            ArtifactKind::Complete => "complete",
            ArtifactKind::Tasks => "tasks",
            ArtifactKind::Decisions => "decisions",
            ArtifactKind::Jira => "jira",
            ArtifactKind::Followup => "followup",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "executive" => Some(ArtifactKind::Executive),
            "complete" => Some(ArtifactKind::Complete),
            "tasks" => Some(ArtifactKind::Tasks),
            "decisions" => Some(ArtifactKind::Decisions),
            "jira" => Some(ArtifactKind::Jira),
            "followup" => Some(ArtifactKind::Followup),
            _ => None,
        }
    }

    /// Name shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            ArtifactKind::Executive => tr!(es: "Resumen ejecutivo", en: "Executive summary"),
            ArtifactKind::Complete => tr!(es: "Resumen completo", en: "Full summary"),
            ArtifactKind::Tasks => tr!(es: "Tareas", en: "Tasks"),
            ArtifactKind::Decisions => tr!(es: "Decisiones", en: "Decisions"),
            ArtifactKind::Jira => tr!(es: "Borradores para Jira", en: "Jira drafts"),
            ArtifactKind::Followup => tr!(es: "Seguimiento", en: "Follow-up"),
        }
    }

    /// Version of the prompt + schema. Bumping it makes new results distinguishable.
    pub fn template_version(self) -> i64 {
        1
    }
}

/// A claim backed by evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidencePoint {
    pub text: String,
    pub segment_ids: Vec<i64>,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Executive {
    pub objective: Option<String>,
    pub points: Vec<EvidencePoint>,
    pub agreements: Vec<EvidencePoint>,
    pub risks: Vec<EvidencePoint>,
    pub next_step: Option<EvidencePoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chapter {
    pub title: String,
    pub start_segment_id: i64,
    pub end_segment_id: i64,
    pub discussion: String,
    pub alternatives: Vec<String>,
    pub agreements: Vec<String>,
    pub open_questions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Complete {
    pub chapters: Vec<Chapter>,
}

/// Human state of a task (spec: sugerida / aceptada / hecha / descartada).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Sugerida,
    Aceptada,
    Hecha,
    Descartada,
}

impl TaskStatus {
    pub const ALL: [TaskStatus; 4] = [
        TaskStatus::Sugerida,
        TaskStatus::Aceptada,
        TaskStatus::Hecha,
        TaskStatus::Descartada,
    ];

    pub fn key(self) -> &'static str {
        match self {
            TaskStatus::Sugerida => "sugerida",
            TaskStatus::Aceptada => "aceptada",
            TaskStatus::Hecha => "hecha",
            TaskStatus::Descartada => "descartada",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        TaskStatus::ALL.into_iter().find(|s| s.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskStatus::Sugerida => tr!(es: "Sugerida", en: "Suggested"),
            TaskStatus::Aceptada => tr!(es: "Aceptada", en: "Accepted"),
            TaskStatus::Hecha => tr!(es: "Hecha", en: "Done"),
            TaskStatus::Descartada => tr!(es: "Descartada", en: "Dismissed"),
        }
    }

    /// Confirmed tasks are on the board (spec: confirm before adding).
    pub fn is_confirmed(self) -> bool {
        matches!(self, TaskStatus::Aceptada | TaskStatus::Hecha)
    }
}

/// A task as the model returns it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskItem {
    pub title: String,
    pub owner: Option<String>,
    /// The date expression exactly as said ("el viernes"), never computed by the model.
    pub due_text: Option<String>,
    pub segment_ids: Vec<i64>,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tasks {
    pub tasks: Vec<TaskItem>,
}

/// Spec: separate proposal, confirmed decision, discarded and replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecisionState {
    Propuesta,
    Confirmada,
    Descartada,
    Reemplazada,
}

impl DecisionState {
    pub const ALL: [DecisionState; 4] = [
        DecisionState::Confirmada,
        DecisionState::Propuesta,
        DecisionState::Reemplazada,
        DecisionState::Descartada,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DecisionState::Propuesta => {
                tr!(es: "Propuestas sin acuerdo", en: "Proposals without agreement")
            }
            DecisionState::Confirmada => {
                tr!(es: "Decisiones confirmadas", en: "Confirmed decisions")
            }
            DecisionState::Descartada => tr!(es: "Descartadas", en: "Discarded"),
            DecisionState::Reemplazada => tr!(es: "Reemplazadas", en: "Replaced"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionItem {
    pub text: String,
    pub state: DecisionState,
    pub reasons: Vec<String>,
    /// What this decision replaces, when it says so.
    pub replaces: Option<String>,
    pub segment_ids: Vec<i64>,
    pub quote: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decisions {
    pub decisions: Vec<DecisionItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    pub text: String,
    /// Inferred by the model rather than said in the meeting (shown as a suggestion).
    pub suggested: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JiraDraft {
    pub issue_type: String,
    pub summary: String,
    pub description: String,
    pub acceptance_criteria: Vec<Criterion>,
    pub labels: Vec<String>,
    pub segment_ids: Vec<i64>,
    pub quote: String,
}

impl JiraDraft {
    /// The issue type shown to the user. `issue_type` keeps the value the model returned
    /// (`Historia`, `Tarea`, `Error`, the schema enum); known values are translated, any
    /// other text is shown as stored.
    pub fn issue_type_label(&self) -> &str {
        match self.issue_type.as_str() {
            "Historia" => tr!(es: "Historia", en: "Story"), // i18n-ignore
            "Tarea" => tr!(es: "Tarea", en: "Task"),        // i18n-ignore
            "Error" => tr!(es: "Error", en: "Bug"),
            other => other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Jira {
    pub drafts: Vec<JiraDraft>,
}

/// One AI correction of a transcript segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SegmentFix {
    pub id: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Corrections {
    pub segments: Vec<SegmentFix>,
}

/// Title and keywords of a meeting.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleTags {
    pub title: String,
    pub tags: Vec<String>,
}

/// Answer to a question about meetings.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// `false` when the evidence sent does not answer the question.
    pub found: bool,
    pub answer: String,
    pub segment_ids: Vec<i64>,
}

// ── JSON schemas (Ollama `format`) ────────────────────────────────────────────

fn nullable_string() -> Value {
    json!({"type": ["string", "null"]})
}

fn ids_schema() -> Value {
    json!({"type": "array", "minItems": 1, "items": {"type": "integer"}})
}

fn strings() -> Value {
    json!({"type": "array", "items": {"type": "string"}})
}

fn object(required: &[&str], properties: Value) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": properties,
    })
}

fn evidence_schema() -> Value {
    object(
        &["text", "segment_ids", "quote"],
        json!({"text": {"type": "string"}, "segment_ids": ids_schema(), "quote": {"type": "string"}}),
    )
}

/// JSON schema of a kind's output.
pub fn schema_for(kind: ArtifactKind) -> Value {
    match kind {
        ArtifactKind::Executive => object(
            &["objective", "points", "agreements", "risks", "next_step"],
            json!({
                "objective": nullable_string(),
                "points": {"type": "array", "maxItems": 5, "items": evidence_schema()},
                "agreements": {"type": "array", "items": evidence_schema()},
                "risks": {"type": "array", "items": evidence_schema()},
                "next_step": {"anyOf": [evidence_schema(), {"type": "null"}]},
            }),
        ),
        ArtifactKind::Complete => object(
            &["chapters"],
            json!({"chapters": {"type": "array", "items": object(
                &["title", "start_segment_id", "end_segment_id", "discussion",
                  "alternatives", "agreements", "open_questions"],
                json!({
                    "title": {"type": "string"},
                    "start_segment_id": {"type": "integer"},
                    "end_segment_id": {"type": "integer"},
                    "discussion": {"type": "string"},
                    "alternatives": strings(),
                    "agreements": strings(),
                    "open_questions": strings(),
                }),
            )}}),
        ),
        ArtifactKind::Tasks => object(
            &["tasks"],
            json!({"tasks": {"type": "array", "items": object(
                &["title", "owner", "due_text", "segment_ids", "quote"],
                json!({
                    "title": {"type": "string"},
                    "owner": nullable_string(),
                    "due_text": nullable_string(),
                    "segment_ids": ids_schema(),
                    "quote": {"type": "string"},
                }),
            )}}),
        ),
        ArtifactKind::Decisions => object(
            &["decisions"],
            json!({"decisions": {"type": "array", "items": object(
                &["text", "state", "reasons", "replaces", "segment_ids", "quote"],
                json!({
                    "text": {"type": "string"},
                    "state": {"type": "string",
                              "enum": ["propuesta", "confirmada", "descartada", "reemplazada"]},
                    "reasons": strings(),
                    "replaces": nullable_string(),
                    "segment_ids": ids_schema(),
                    "quote": {"type": "string"},
                }),
            )}}),
        ),
        ArtifactKind::Jira => object(
            &["drafts"],
            json!({"drafts": {"type": "array", "items": object(
                &["issue_type", "summary", "description", "acceptance_criteria", "labels",
                  "segment_ids", "quote"],
                json!({
                    // i18n-ignore
                    "issue_type": {"type": "string", "enum": ["Historia", "Tarea", "Error"]},
                    "summary": {"type": "string"},
                    "description": {"type": "string"},
                    "acceptance_criteria": {"type": "array", "items": object(
                        &["text", "suggested"],
                        json!({"text": {"type": "string"}, "suggested": {"type": "boolean"}}),
                    )},
                    "labels": strings(),
                    "segment_ids": ids_schema(),
                    "quote": {"type": "string"},
                }),
            )}}),
        ),
        ArtifactKind::Followup => object(
            &["items"],
            json!({"items": {"type": "array", "items": object(
                &["topic", "reason"],
                json!({"topic": {"type": "string"}, "reason": {"type": "string"}}),
            )}}),
        ),
    }
}

pub fn corrections_schema() -> Value {
    object(
        &["segments"],
        json!({"segments": {"type": "array", "items": object(
            &["id", "text"],
            json!({"id": {"type": "integer"}, "text": {"type": "string"}}),
        )}}),
    )
}

pub fn title_schema() -> Value {
    object(
        &["title", "tags"],
        json!({"title": {"type": "string"}, "tags": {"type": "array", "maxItems": 5, "items": {"type": "string"}}}),
    )
}

pub fn answer_schema() -> Value {
    object(
        &["found", "answer", "segment_ids"],
        json!({
            "found": {"type": "boolean"},
            "answer": {"type": "string"},
            "segment_ids": {"type": "array", "items": {"type": "integer"}},
        }),
    )
}

/// Minimal schema used to check that a model honours structured outputs.
pub fn probe_schema() -> Value {
    object(&["ok"], json!({"ok": {"type": "boolean"}}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip_through_their_keys() {
        for kind in ArtifactKind::PER_RECORDING
            .into_iter()
            .chain([ArtifactKind::Followup])
        {
            assert_eq!(ArtifactKind::from_key(kind.key()), Some(kind));
        }
        assert_eq!(ArtifactKind::from_key("otro"), None);
        for status in TaskStatus::ALL {
            assert_eq!(TaskStatus::from_key(status.key()), Some(status));
        }
    }

    #[test]
    fn schemas_forbid_extra_fields_and_require_evidence() {
        let tasks = schema_for(ArtifactKind::Tasks);
        let item = &tasks["properties"]["tasks"]["items"];
        assert_eq!(item["additionalProperties"], false);
        assert_eq!(item["properties"]["segment_ids"]["minItems"], 1);
        assert!(item["required"]
            .as_array()
            .expect("required")
            .iter()
            .any(|r| r == "quote"));
        let exec = schema_for(ArtifactKind::Executive);
        assert_eq!(exec["properties"]["points"]["maxItems"], 5);
    }

    #[test]
    fn unknown_fields_and_states_are_rejected_by_serde() {
        let extra = r#"{"tasks":[{"title":"x","owner":null,"due_text":null,"segment_ids":[1],"quote":"q","status":"hecha"}]}"#;
        assert!(serde_json::from_str::<Tasks>(extra).is_err());
        let bad_state = r#"{"decisions":[{"text":"x","state":"quizas","reasons":[],"replaces":null,"segment_ids":[1],"quote":"q"}]}"#;
        assert!(serde_json::from_str::<Decisions>(bad_state).is_err());
    }
}
