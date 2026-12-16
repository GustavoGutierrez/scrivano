//! The one exporter (spec §8): Markdown, TXT, SRT, WebVTT and JSON for transcripts, and
//! CSV/JSON for tasks and Jira drafts. Every format reads the same source of truth — the
//! segments stored in SQLite with the user's corrections and the voice names — and falls
//! back to the saved text only for old recordings without segments. Untrusted text
//! written to CSV is escaped so spreadsheets never run it as a formula.

use std::path::Path;

use anyhow::{Context, Result};
use serde_json::json;

use crate::chapters::Chapter;
use crate::database::{Database, RecordingEntry, TranscriptSegment};
use crate::library_index::display_title;
use crate::moments::{Moment, MomentKind};
use crate::notebook::artifacts::{self, ActionRow};
use crate::notebook::dates::short_label;
use crate::notebook::model::{ArtifactKind, DecisionState, Decisions, Executive, JiraDraft};
use crate::notebook::voices::{self, VoiceNames};
use crate::transcript_view::format_offset;

/// One line of a transcript export.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportSegment {
    pub id: i64,
    pub start_sec: f64,
    pub end_sec: f64,
    pub speaker: Option<String>,
    pub text: String,
}

/// Everything a transcript export needs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExportDoc {
    pub title: String,
    pub created_at: String,
    pub duration: String,
    pub source_app: Option<String>,
    pub tags: Option<String>,
    pub segments: Vec<ExportSegment>,
    /// Moments the person marked (see [`crate::moments`]).
    pub moments: Vec<Moment>,
    /// Chapters of screen sharing in Google Meet (see [`crate::chapters`]).
    pub chapters: Vec<Chapter>,
    /// Text of old recordings without segments.
    pub fallback_text: String,
    pub executive: Option<Executive>,
    pub tasks: Vec<ActionRow>,
    pub decisions: Option<Decisions>,
}

/// Segments as exported: corrected text and voice names.
pub fn export_segments(segments: &[TranscriptSegment], names: &VoiceNames) -> Vec<ExportSegment> {
    segments
        .iter()
        .filter(|s| !s.display_text().trim().is_empty())
        .map(|s| ExportSegment {
            id: s.id,
            start_sec: s.start_sec,
            end_sec: s.end_sec,
            speaker: names.label_of_segment(s).map(str::to_string),
            text: s.display_text().trim().to_string(),
        })
        .collect()
}

/// Reads a recording's export data from the database.
pub fn load_doc(db: &Database, entry: &RecordingEntry) -> Result<ExportDoc> {
    let segments = db.get_segments_by_recording(entry.id)?;
    let names = voices::load(db.conn(), entry.id)?;
    let moments = crate::moments::of_recording(db.conn(), entry.id)?;
    let presentations = crate::meeting::presentation_events_of_recording(db.conn(), entry.id)?;
    let fallback_text = if segments.is_empty() {
        std::fs::read_to_string(&entry.filepath).unwrap_or_default()
    } else {
        String::new()
    };
    let valid = |kind| -> Result<Option<serde_json::Value>> {
        Ok(artifacts::latest(db.conn(), entry.id, kind)?
            .filter(|a| a.valid)
            .map(|a| a.json))
    };
    Ok(ExportDoc {
        title: display_title(entry).to_string(),
        created_at: entry.created_at.clone(),
        duration: entry.duration_display(),
        source_app: entry.source_app.clone(),
        tags: entry.tags.clone(),
        segments: export_segments(&segments, &names),
        moments,
        chapters: crate::chapters::chapters(&presentations, entry.duration_secs),
        fallback_text,
        executive: valid(ArtifactKind::Executive)?.and_then(|v| serde_json::from_value(v).ok()),
        tasks: artifacts::actions_for_recording(db.conn(), entry.id)?,
        decisions: valid(ArtifactKind::Decisions)?.and_then(|v| serde_json::from_value(v).ok()),
    })
}

fn line(segment: &ExportSegment) -> String {
    match &segment.speaker {
        Some(voice) => format!("{voice}: {}", segment.text),
        None => segment.text.clone(),
    }
}

/// Plain text: `[mm:ss] Voz: texto` per line.
pub fn to_txt(doc: &ExportDoc) -> String {
    if doc.segments.is_empty() {
        return doc.fallback_text.clone();
    }
    let mut out = doc
        .segments
        .iter()
        .map(|s| format!("[{}] {}", format_offset(s.start_sec), line(s)))
        .collect::<Vec<_>>()
        .join("\n");
    out.push('\n');
    out
}

/// Markdown with metadata, AI results (when valid) and the transcript.
pub fn to_markdown(doc: &ExportDoc) -> String {
    let mut out = format!("# {}\n\n", doc.title);
    let (created_at, duration) = (&doc.created_at, &doc.duration);
    out.push_str(&trf!(
        es: "- **Fecha:** {created_at}\n- **Duración:** {duration}\n",
        en: "- **Date:** {created_at}\n- **Duration:** {duration}\n",
    ));
    if let Some(app) = doc.source_app.as_deref().filter(|a| !a.trim().is_empty()) {
        out.push_str(&trf!(es: "- **Origen:** {app}\n", en: "- **Source:** {app}\n"));
    }
    if let Some(tags) = doc.tags.as_deref().filter(|t| !t.trim().is_empty()) {
        out.push_str(&trf!(es: "- **Etiquetas:** {tags}\n", en: "- **Tags:** {tags}\n"));
    }
    if let Some(exec) = &doc.executive {
        out.push_str(tr!(
            es: "\n## Resumen ejecutivo\n\n",
            en: "\n## Executive summary\n\n",
        ));
        if let Some(objective) = &exec.objective {
            out.push_str(&trf!(
                es: "**Objetivo:** {objective}\n\n",
                en: "**Objective:** {objective}\n\n",
            ));
        }
        for p in &exec.points {
            out.push_str(&format!("- {}\n", p.text));
        }
        if !exec.agreements.is_empty() {
            out.push_str(tr!(es: "\n**Acuerdos**\n\n", en: "\n**Agreements**\n\n"));
            for p in &exec.agreements {
                out.push_str(&format!("- {}\n", p.text));
            }
        }
        if !exec.risks.is_empty() {
            out.push_str(tr!(es: "\n**Riesgos**\n\n", en: "\n**Risks**\n\n"));
            for p in &exec.risks {
                out.push_str(&format!("- {}\n", p.text));
            }
        }
        if let Some(next) = &exec.next_step {
            let next = &next.text;
            out.push_str(&trf!(
                es: "\n**Próximo paso:** {next}\n",
                en: "\n**Next step:** {next}\n",
            ));
        }
    }
    let visible: Vec<&ActionRow> = doc
        .tasks
        .iter()
        .filter(|t| t.status != crate::notebook::model::TaskStatus::Descartada)
        .collect();
    if !visible.is_empty() {
        out.push_str(tr!(es: "\n## Próximos pasos\n\n", en: "\n## Next steps\n\n"));
        for t in visible {
            let done = if t.status == crate::notebook::model::TaskStatus::Hecha {
                "x"
            } else {
                " "
            };
            out.push_str(&format!("- [{done}] {}", t.title));
            if let Some(owner) = &t.owner {
                out.push_str(&format!(" — {owner}"));
            }
            if let Some(due) = task_due_label(t) {
                out.push_str(&format!(" ({due})"));
            }
            out.push_str(&format!(" _[{}]_\n", t.status.label().to_lowercase()));
        }
    }
    if let Some(decisions) = doc.decisions.as_ref().filter(|d| !d.decisions.is_empty()) {
        out.push_str(tr!(es: "\n## Decisiones\n", en: "\n## Decisions\n"));
        for state in DecisionState::ALL {
            let items: Vec<_> = decisions
                .decisions
                .iter()
                .filter(|d| d.state == state)
                .collect();
            if items.is_empty() {
                continue;
            }
            out.push_str(&format!("\n### {}\n\n", state.label()));
            for d in items {
                out.push_str(&format!("- {}", d.text));
                if !d.reasons.is_empty() {
                    let reasons = d.reasons.join("; ");
                    out.push_str(&trf!(es: " (motivo: {reasons})", en: " (reason: {reasons})"));
                }
                out.push('\n');
            }
        }
    }
    if !doc.chapters.is_empty() {
        out.push_str(tr!(es: "\n## Capítulos\n\n", en: "\n## Chapters\n\n"));
        for chapter in &doc.chapters {
            out.push_str(&format!(
                "- **{}** — {}\n",
                crate::chapters::span_text(chapter),
                crate::chapters::presenter_text(chapter)
            ));
        }
    }
    if !doc.moments.is_empty() {
        out.push_str(tr!(es: "\n## Marcas\n\n", en: "\n## Markers\n\n"));
        for moment in &doc.moments {
            out.push_str(&format!("- **{}**", format_offset(moment.offset_sec)));
            if moment.kind != MomentKind::None {
                out.push_str(&format!(" — {}", crate::moments::kind_label(moment.kind)));
            }
            if let Some(label) = &moment.label {
                out.push_str(&format!(" — {label}"));
            }
            out.push('\n');
        }
    }
    out.push_str(tr!(es: "\n## Transcripción\n\n", en: "\n## Transcript\n\n"));
    if doc.segments.is_empty() {
        out.push_str(&doc.fallback_text);
        out.push('\n');
    } else {
        for s in &doc.segments {
            out.push_str(&format!(
                "**[{}]** {}\n\n",
                format_offset(s.start_sec),
                line(s)
            ));
        }
    }
    out
}

/// Due date as shown: the resolved date, or the words said.
pub fn task_due_label(task: &ActionRow) -> Option<String> {
    match (task.due_date, &task.due_text) {
        (Some(date), _) => Some(short_label(date)),
        (None, Some(text)) => Some(text.clone()),
        (None, None) => None,
    }
}

/// Subtitle cue text never contains a blank line (it would end the cue).
fn cue_text(segment: &ExportSegment) -> String {
    line(segment)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn to_srt(doc: &ExportDoc) -> String {
    doc.segments
        .iter()
        .enumerate()
        .map(|(i, s)| {
            format!(
                "{}\n{} --> {}\n{}\n",
                i + 1,
                format_srt_timestamp(s.start_sec),
                format_srt_timestamp(s.end_sec.max(s.start_sec)),
                cue_text(s)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn to_vtt(doc: &ExportDoc) -> String {
    let mut out = String::from("WEBVTT\n");
    for s in &doc.segments {
        let text = match &s.speaker {
            // WebVTT voice span: <v Name>text
            Some(voice) => format!(
                "<v {}>{}",
                voice.replace(['<', '>'], ""),
                s.text.replace("\n\n", "\n")
            ),
            None => cue_text(s),
        };
        out.push_str(&format!(
            "\n{} --> {}\n{}\n",
            format_vtt_timestamp(s.start_sec),
            format_vtt_timestamp(s.end_sec.max(s.start_sec)),
            text
        ));
    }
    out
}

pub fn to_json(doc: &ExportDoc) -> String {
    let value = json!({
        "recording": {
            "title": doc.title,
            "created_at": doc.created_at,
            "duration": doc.duration,
            "source_app": doc.source_app,
            "tags": doc.tags,
        },
        "moments": doc.moments.iter().map(|m| json!({
            "timestamp_sec": m.offset_sec, "kind": m.kind.key(), "label": m.label,
            "source": m.source.key(),
        })).collect::<Vec<_>>(),
        "chapters": doc.chapters.iter().map(|c| json!({
            "start_sec": c.start_sec, "end_sec": c.end_sec, "presenter": c.presenter,
        })).collect::<Vec<_>>(),
        "segments": doc.segments.iter().map(|s| json!({
            "id": s.id, "start_sec": s.start_sec, "end_sec": s.end_sec,
            "speaker": s.speaker, "text": s.text,
        })).collect::<Vec<_>>(),
        "text": (doc.segments.is_empty()).then_some(&doc.fallback_text),
        "executive": doc.executive,
        "tasks": tasks_json_value(&doc.tasks),
        "decisions": doc.decisions,
    });
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

// ── CSV ───────────────────────────────────────────────────────────────────────

/// One CSV cell. Text starting with `=`, `+`, `-`, `@`, tab or carriage return is
/// prefixed with `'` so spreadsheets show it instead of running it; cells with commas,
/// quotes or line breaks are quoted.
pub fn csv_cell(value: &str) -> String {
    let guarded = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r', ';']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

fn csv_row(cells: &[String]) -> String {
    cells
        .iter()
        .map(|c| csv_cell(c))
        .collect::<Vec<_>>()
        .join(",")
}

/// Tasks as CSV (UTF-8 with BOM so spreadsheets detect the encoding).
pub fn tasks_csv(tasks: &[ActionRow], meeting: &str, times: &dyn Fn(i64) -> Option<f64>) -> String {
    let mut out = String::from("\u{feff}");
    out.push_str(&csv_row(
        &[
            tr!(es: "Tarea", en: "Task"),
            tr!(es: "Responsable", en: "Owner"),
            tr!(es: "Fecha", en: "Due date"),
            tr!(es: "Fecha dicha", en: "Date as said"),
            tr!(es: "Estado", en: "Status"),
            tr!(es: "Cita", en: "Quote"),
            tr!(es: "Reunión", en: "Meeting"),
            tr!(es: "Minuto", en: "Minute"),
        ]
        .map(String::from),
    ));
    out.push_str("\r\n");
    for t in tasks {
        let minute = t
            .segment_ids
            .first()
            .and_then(|id| times(*id))
            .map(format_offset)
            .unwrap_or_default();
        out.push_str(&csv_row(&[
            t.title.clone(),
            t.owner.clone().unwrap_or_default(),
            t.due_date.map(|d| d.to_string()).unwrap_or_default(),
            t.due_text.clone().unwrap_or_default(),
            t.status.label().to_string(),
            t.quote.clone(),
            meeting.to_string(),
            minute,
        ]));
        out.push_str("\r\n");
    }
    out
}

fn tasks_json_value(tasks: &[ActionRow]) -> serde_json::Value {
    json!(tasks
        .iter()
        .map(|t| json!({
            "title": t.title,
            "owner": t.owner,
            "due_date": t.due_date.map(|d| d.to_string()),
            "due_text": t.due_text,
            "status": t.status.key(),
            "segment_ids": t.segment_ids,
            "quote": t.quote,
        }))
        .collect::<Vec<_>>())
}

pub fn tasks_json(tasks: &[ActionRow]) -> String {
    serde_json::to_string_pretty(&tasks_json_value(tasks)).unwrap_or_default()
}

/// Column names of the Jira CSV import (kept simple: rename the four columns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraColumns {
    pub summary: String,
    pub issue_type: String,
    pub description: String,
    pub labels: String,
}

impl Default for JiraColumns {
    fn default() -> Self {
        Self {
            summary: "Summary".into(),
            issue_type: "Issue Type".into(),
            description: "Description".into(),
            labels: "Labels".into(),
        }
    }
}

impl JiraColumns {
    /// Parses "Summary, Issue Type, Description, Labels"; missing names keep defaults.
    pub fn parse(text: &str) -> Self {
        let mut columns = Self::default();
        let names: Vec<String> = text.split(',').map(|n| n.trim().to_string()).collect();
        let slots = [
            &mut columns.summary,
            &mut columns.issue_type,
            &mut columns.description,
            &mut columns.labels,
        ];
        for (slot, name) in slots.into_iter().zip(names) {
            if !name.is_empty() {
                *slot = name;
            }
        }
        columns
    }

    pub fn to_setting(&self) -> String {
        [
            &self.summary,
            &self.issue_type,
            &self.description,
            &self.labels,
        ]
        .map(|s| s.as_str())
        .join(", ")
    }
}

/// Description with the criteria (suggested ones marked) and the source meeting.
fn jira_description(draft: &JiraDraft, source: &str) -> String {
    let mut text = draft.description.trim().to_string();
    if !draft.acceptance_criteria.is_empty() {
        text.push_str(tr!(
            es: "\n\nCriterios de aceptación:",
            en: "\n\nAcceptance criteria:",
        ));
        for c in &draft.acceptance_criteria {
            let mark = if c.suggested {
                tr!(es: " (sugerido)", en: " (suggested)")
            } else {
                ""
            };
            text.push_str(&format!("\n- {}{mark}", c.text));
        }
    }
    let quote = &draft.quote;
    text.push_str(&trf!(
        es: "\n\nFuente: {source} — «{quote}»",
        en: "\n\nSource: {source} - \"{quote}\"",
    ));
    text
}

/// Jira drafts as CSV for the importer. Never published anywhere.
pub fn jira_csv(drafts: &[JiraDraft], columns: &JiraColumns, source: &str) -> String {
    let mut out = String::from("\u{feff}");
    out.push_str(&csv_row(&[
        columns.summary.clone(),
        columns.issue_type.clone(),
        columns.description.clone(),
        columns.labels.clone(),
    ]));
    out.push_str("\r\n");
    for d in drafts {
        out.push_str(&csv_row(&[
            d.summary.clone(),
            d.issue_type.clone(),
            jira_description(d, source),
            // Jira splits labels on spaces.
            d.labels
                .iter()
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join("-"))
                .collect::<Vec<_>>()
                .join(" "),
        ]));
        out.push_str("\r\n");
    }
    out
}

pub fn jira_json(drafts: &[JiraDraft], source: &str) -> String {
    serde_json::to_string_pretty(&json!({"source": source, "drafts": drafts})).unwrap_or_default()
}

/// Writes plain text segments (kept for older callers and tests).
pub fn export_to_txt(segments: &[TranscriptSegment], output_path: &Path) -> Result<()> {
    let doc = ExportDoc {
        segments: export_segments(segments, &VoiceNames::default()),
        ..ExportDoc::default()
    };
    std::fs::write(output_path, to_txt(&doc)).context("Failed to write TXT file")
}

/// Format timestamp as HH:MM:SS
pub fn format_timestamp(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!(
        "{:02}:{:02}:{:02}",
        total / 3600,
        (total % 3600) / 60,
        total % 60
    )
}

fn split_ms(seconds: f64) -> (u64, u64, u64, u64) {
    let total_ms = (seconds.max(0.0) * 1000.0).round() as u64;
    (
        total_ms / 3_600_000,
        (total_ms % 3_600_000) / 60_000,
        (total_ms % 60_000) / 1000,
        total_ms % 1000,
    )
}

/// Format timestamp for SRT (HH:MM:SS,mmm)
pub fn format_srt_timestamp(seconds: f64) -> String {
    let (h, m, s, ms) = split_ms(seconds);
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

/// Format timestamp for WebVTT (HH:MM:SS.mmm)
pub fn format_vtt_timestamp(seconds: f64) -> String {
    let (h, m, s, ms) = split_ms(seconds);
    format!("{h:02}:{m:02}:{s:02}.{ms:03}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notebook::model::{Criterion, DecisionItem, EvidencePoint, TaskStatus};
    use chrono::NaiveDate;

    fn doc() -> ExportDoc {
        ExportDoc {
            title: "Planificación del sprint".into(),
            created_at: "2026-10-20 10:00:00".into(),
            duration: "42:15".into(),
            source_app: Some("Google Meet".into()),
            tags: Some("release, sprint".into()),
            segments: vec![
                ExportSegment {
                    id: 1,
                    start_sec: 0.0,
                    end_sec: 2.5,
                    speaker: Some("Yo".into()),
                    text: "Buenos días.".into(),
                },
                ExportSegment {
                    id: 2,
                    start_sec: 504.25,
                    end_sec: 507.0,
                    speaker: Some("Laura".into()),
                    text: "Preparo la etiqueta.".into(),
                },
            ],
            moments: vec![
                Moment {
                    id: 1,
                    offset_sec: 504.0,
                    kind: MomentKind::None,
                    label: Some("etiqueta".into()),
                    source: crate::moments::MomentSource::App,
                    created_at: String::new(),
                },
                Moment {
                    id: 2,
                    offset_sec: 506.0,
                    kind: MomentKind::Decision,
                    label: None,
                    source: crate::moments::MomentSource::Meet,
                    created_at: String::new(),
                },
            ],
            chapters: vec![Chapter {
                start_sec: 500.0,
                end_sec: 1342.0,
                presenter: Some("Laura".into()),
            }],
            fallback_text: String::new(),
            executive: Some(Executive {
                objective: Some("Cerrar la versión 1.4".into()),
                points: vec![EvidencePoint {
                    text: "Se publica el viernes".into(),
                    segment_ids: vec![2],
                    quote: "q".into(),
                }],
                ..Executive::default()
            }),
            tasks: vec![
                task("Preparar la etiqueta", TaskStatus::Aceptada),
                task("Idea", TaskStatus::Descartada),
            ],
            decisions: Some(Decisions {
                decisions: vec![DecisionItem {
                    text: "Publicar el viernes".into(),
                    state: DecisionState::Confirmada,
                    reasons: vec!["el cliente lo pidió".into()],
                    replaces: None,
                    segment_ids: vec![2],
                    quote: "q".into(),
                }],
            }),
        }
    }

    fn task(title: &str, status: TaskStatus) -> ActionRow {
        ActionRow {
            id: 1,
            recording_id: 1,
            artifact_id: 1,
            title: title.into(),
            owner: Some("Laura".into()),
            due_text: Some("el viernes".into()),
            due_date: NaiveDate::from_ymd_opt(2026, 10, 23),
            status,
            segment_ids: vec![2],
            quote: "=HYPERLINK(\"http://x\")".into(),
        }
    }

    #[test]
    fn txt_uses_voices_and_corrected_text() {
        assert_eq!(
            to_txt(&doc()),
            "[00:00] Yo: Buenos días.\n[08:24] Laura: Preparo la etiqueta.\n"
        );
        let legacy = ExportDoc {
            fallback_text: "texto antiguo".into(),
            ..ExportDoc::default()
        };
        assert_eq!(to_txt(&legacy), "texto antiguo");
    }

    #[test]
    fn markdown_has_summary_tasks_decisions_marks_and_transcript() {
        let md = to_markdown(&doc());
        assert!(md.starts_with("# Planificación del sprint\n"));
        assert!(md.contains("**Objetivo:** Cerrar la versión 1.4"));
        assert!(md.contains("- [ ] Preparar la etiqueta — Laura (Vie, 23 oct) _[aceptada]_"));
        assert!(!md.contains("Idea"), "discarded tasks are left out");
        assert!(md.contains(
            "### Decisiones confirmadas\n\n- Publicar el viernes (motivo: el cliente lo pidió)"
        ));
        assert!(md.contains("\n## Marcas\n\n- **08:24** — etiqueta\n- **08:26** — Decisión\n"));
        assert!(md.contains("\n## Capítulos\n\n- **08:20–22:22** — Laura presenta\n"));
        let plain = ExportDoc {
            moments: vec![],
            chapters: vec![],
            ..doc()
        };
        let md = to_markdown(&plain);
        assert!(!md.contains("## Marcas") && !md.contains("## Capítulos"));
        assert!(md.contains("**[08:24]** Laura: Preparo la etiqueta."));
    }

    #[test]
    fn markdown_and_csv_headings_follow_english() {
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            let md = to_markdown(&doc());
            assert!(md.contains("- **Date:** 2026-10-20 10:00:00\n- **Duration:** 42:15\n"));
            assert!(md.contains("**Objective:** Cerrar la versión 1.4"));
            assert!(md.contains("(reason: el cliente lo pidió)"));
            assert!(md.contains("\n## Transcript\n\n"));
            let csv = tasks_csv(&doc().tasks, "x", &|_| None);
            assert!(csv
                .trim_start_matches('\u{feff}')
                .starts_with("Task,Owner,Due date,Date as said,Status,Quote,Meeting,Minute\r\n"));
        });
    }

    #[test]
    fn srt_and_vtt_have_exact_times_and_speakers() {
        let srt = to_srt(&doc());
        assert_eq!(
            srt,
            "1\n00:00:00,000 --> 00:00:02,500\nYo: Buenos días.\n\n2\n00:08:24,250 --> 00:08:27,000\nLaura: Preparo la etiqueta.\n"
        );
        let vtt = to_vtt(&doc());
        assert!(vtt.starts_with("WEBVTT\n\n00:00:00.000 --> 00:00:02.500\n<v Yo>Buenos días.\n"));
        assert!(vtt.contains("00:08:24.250 --> 00:08:27.000\n<v Laura>Preparo la etiqueta."));
    }

    #[test]
    fn json_is_valid_and_complete() {
        let value: serde_json::Value = serde_json::from_str(&to_json(&doc())).expect("json");
        assert_eq!(value["segments"][1]["speaker"], "Laura");
        assert_eq!(value["segments"][1]["id"], 2);
        assert_eq!(value["tasks"][0]["status"], "aceptada");
        assert_eq!(value["tasks"][0]["due_date"], "2026-10-23");
        assert_eq!(value["decisions"]["decisions"][0]["state"], "confirmada");
        assert!(value["text"].is_null());
        assert_eq!(value["moments"][0]["timestamp_sec"], 504.0);
        assert_eq!(value["moments"][0]["kind"], "none");
        assert_eq!(value["moments"][0]["label"], "etiqueta");
        assert_eq!(value["moments"][1]["kind"], "decision");
        assert_eq!(value["moments"][1]["source"], "meet");
        assert!(value["moments"][1]["label"].is_null());
        assert_eq!(value["chapters"][0]["presenter"], "Laura");
        assert_eq!(value["chapters"][0]["end_sec"], 1342.0);
    }

    #[test]
    fn csv_cells_escape_formulas_quotes_and_line_breaks() {
        assert_eq!(csv_cell("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(csv_cell("+34 600"), "'+34 600");
        assert_eq!(csv_cell("-1"), "'-1");
        assert_eq!(csv_cell("@cmd"), "'@cmd");
        assert_eq!(csv_cell("\tx"), "'\tx");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("dijo \"sí\""), "\"dijo \"\"sí\"\"\"");
        assert_eq!(csv_cell("=1,2"), "\"'=1,2\"");
        assert_eq!(csv_cell("línea\nnueva"), "\"línea\nnueva\"");
        assert_eq!(csv_cell("normal"), "normal");
    }

    #[test]
    fn tasks_csv_is_utf8_with_escaped_quotes_and_minutes_from_sqlite() {
        let csv = tasks_csv(&doc().tasks, "Planificación", &|id| {
            (id == 2).then_some(504.25)
        });
        assert!(csv.starts_with('\u{feff}'));
        let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').split("\r\n").collect();
        assert_eq!(
            lines[0],
            "Tarea,Responsable,Fecha,Fecha dicha,Estado,Cita,Reunión,Minuto"
        );
        assert_eq!(
            lines[1],
            "Preparar la etiqueta,Laura,2026-10-23,el viernes,Aceptada,\"'=HYPERLINK(\"\"http://x\"\")\",Planificación,08:24"
        );
        let json: serde_json::Value =
            serde_json::from_str(&tasks_json(&doc().tasks)).expect("json");
        assert_eq!(json[1]["status"], "descartada");
    }

    #[test]
    fn jira_csv_uses_the_column_mapping_and_marks_suggested_criteria() {
        let draft = JiraDraft {
            issue_type: "Tarea".into(),
            summary: "-Preparar etiqueta".into(),
            description: "Etiqueta de la 1.4".into(),
            acceptance_criteria: vec![
                Criterion {
                    text: "Tag creado".into(),
                    suggested: false,
                },
                Criterion {
                    text: "CI en verde".into(),
                    suggested: true,
                },
            ],
            labels: vec!["release 1.4".into(), "sprint".into()],
            segment_ids: vec![2],
            quote: "Preparo la etiqueta".into(),
        };
        let columns = JiraColumns::parse("Resumen, Tipo, ,Etiquetas");
        assert_eq!(
            columns.description, "Description",
            "blank keeps the default"
        );
        let csv = jira_csv(
            std::slice::from_ref(&draft),
            &columns,
            "Planificación · 08:24",
        );
        let body = csv.trim_start_matches('\u{feff}');
        assert!(body.starts_with(
            "Resumen,Tipo,Description,Etiquetas\r\n'-Preparar etiqueta,Tarea,\"Etiqueta de la 1.4"
        ));
        assert!(body.contains("- CI en verde (sugerido)"));
        assert!(body.contains("Fuente: Planificación · 08:24 — «Preparo la etiqueta»"));
        assert!(body.contains(",release-1.4 sprint\r\n"));
        let json: serde_json::Value =
            serde_json::from_str(&jira_json(&[draft], "x")).expect("json");
        assert_eq!(
            json["drafts"][0]["acceptance_criteria"][1]["suggested"],
            true
        );
        assert_eq!(JiraColumns::parse(&columns.to_setting()), columns);
    }

    #[test]
    fn timestamps_round_to_milliseconds() {
        assert_eq!(format_srt_timestamp(1.9995), "00:00:02,000");
        assert_eq!(format_vtt_timestamp(3725.5), "01:02:05.500");
        assert_eq!(format_timestamp(-3.0), "00:00:00");
    }
}
