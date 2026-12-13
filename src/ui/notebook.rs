//! The smart notebook in the detail view (spec §7–§9): structured results of the local
//! AI with their evidence (executive / complete summary, next steps, decisions, Jira
//! drafts), their versions and staleness, the job state of each one, "Pregunta a esta
//! reunión…", the follow-up agenda of a project, voice names and the consent dialog of
//! a remote provider. Database changes are collected as [`NbAction`]s and applied after
//! drawing.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Align, Layout};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::theme::*;
use super::{App, DetailTab, SummaryVariant};
use crate::database::{Database, RecordingEntry};
use crate::export::{self, task_due_label, JiraColumns};
use crate::library_index::display_title;
use crate::notebook::artifacts::{self, ActionRow, ArtifactRow};
use crate::notebook::ask::{self, AskResult, NOT_FOUND};
use crate::notebook::embedded::EmbeddedConfig;
use crate::notebook::followup::{self, Agenda};
use crate::notebook::jobs::{self, JobEvent, JobRow, JobStatus, Stage};
use crate::notebook::model::{
    ArtifactKind, Complete, DecisionState, Decisions, EvidencePoint, Executive, Jira, TaskStatus,
};
use crate::notebook::openai_compat::ServerConfig;
use crate::notebook::search::{self, Scope};
use crate::notebook::validate::{evidence_anchor, AnchorSegment};
use crate::notebook::voices::{self, VoiceNames};
use crate::notebook::worker::{self, stage_of, PendingConsent, Requested, WorkerConfig};
use crate::settings_store::AiProvider;
use crate::transcript_view::format_offset;

/// Which meetings "Pregunta a esta reunión…" reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum AskScope {
    #[default]
    Recording,
    Project,
    Library,
}

/// Owner and date being edited for one task.
pub(super) struct TaskEdit {
    id: i64,
    owner: String,
    due: String,
}

/// Results of one recording, read from SQLite.
pub(super) struct NotebookData {
    recording_id: i64,
    latest: HashMap<ArtifactKind, ArtifactRow>,
    versions: HashMap<ArtifactKind, Vec<ArtifactRow>>,
    actions: Vec<ActionRow>,
    /// Newest job of each (stage, kind).
    jobs: HashMap<(Stage, Option<String>), JobRow>,
    /// Start time and text of every segment (evidence links use SQLite times).
    segments: Vec<AnchorSegment>,
    has_text: bool,
}

impl NotebookData {
    fn job(&self, stage: Stage, kind: Option<&str>) -> Option<&JobRow> {
        self.jobs.get(&(stage, kind.map(str::to_string)))
    }

    /// Segment and time a claim links to (the one holding its quote).
    fn time_of(&self, ids: &[i64], quote: &str) -> Option<(i64, f64)> {
        evidence_anchor(ids, quote, &self.segments)
    }
}

/// State of the notebook views.
#[derive(Default)]
pub(super) struct NotebookUi {
    data: Option<NotebookData>,
    /// Stored results changed: reload before drawing.
    pub(super) dirty: bool,
    /// Segment highlighted in the transcript after following evidence.
    pub(super) focus_segment: Option<(i64, i64)>,
    pub(super) focus_scroll_pending: bool,
    /// Evidence of another recording: jump once it is open.
    pending_jump: Option<(i64, i64, f64)>,
    ask_query: String,
    ask_scope: AskScope,
    ask_result: Option<(i64, AskResult)>,
    ask_pending: Option<(i64, Receiver<Result<AskResult, String>>)>,
    task_edit: Option<TaskEdit>,
    /// Older version shown instead of the latest, per kind.
    shown_version: HashMap<ArtifactKind, i64>,
    versions_open: Option<ArtifactKind>,
    followup: Option<Agenda>,
    pub(super) voices_open: bool,
    pub(super) voice_buffers: HashMap<String, String>,
    voices_cache: Option<(i64, VoiceNames)>,
    consent: Option<PendingConsent>,
    /// "Permitir un proveedor remoto" waiting for confirmation.
    pub(super) remote_confirm: bool,
}

/// What the user asked for while the notebook was drawn.
pub(super) enum NbAction {
    Request(ArtifactKind),
    Transcribe,
    RetryJob(i64),
    CancelJob(i64),
    TaskStatus(i64, TaskStatus),
    StartTaskEdit(ActionRow),
    SaveTaskEdit,
    CancelTaskEdit,
    /// Recording, segment and (when known) time of a piece of evidence.
    Jump(i64, i64, Option<f64>),
    ToggleVersions(ArtifactKind),
    ShowVersion(ArtifactKind, Option<i64>),
    ExportTasks(&'static str),
    ExportJira(&'static str),
    Ask,
    PrepareFollowup(String),
    CloseFollowup,
    SaveFollowup,
}

fn load_data(db: &Database, recording_id: i64) -> rusqlite::Result<NotebookData> {
    let conn = db.conn();
    let mut latest = HashMap::new();
    let mut versions = HashMap::new();
    for kind in ArtifactKind::PER_RECORDING {
        let all = artifacts::versions(conn, recording_id, kind)?;
        if let Some(first) = all.first() {
            latest.insert(kind, first.clone());
            versions.insert(kind, all);
        }
    }
    let mut job_map = HashMap::new();
    for job in jobs::jobs_for_recording(conn, recording_id)? {
        job_map.insert((job.stage, job.kind.clone()), job);
    }
    let segments = db.get_segments_by_recording(recording_id)?;
    Ok(NotebookData {
        recording_id,
        latest,
        versions,
        actions: artifacts::actions_for_recording(conn, recording_id)?,
        jobs: job_map,
        segments: segments
            .iter()
            .map(|s| AnchorSegment {
                id: s.id,
                start_sec: s.start_sec,
                text: s.display_text().to_string(),
            })
            .collect(),
        has_text: segments.iter().any(|s| !s.display_text().trim().is_empty()),
    })
}

/// Time link to a moment of the recording ("08:24").
fn time_link(ui: &mut egui::Ui, secs: f64, tooltip: &str) -> egui::Response {
    let label = format_offset(secs);
    ui.add(
        ActionButton::new(ButtonKind::Ghost, &label)
            .icon(icons::PLAY)
            .tooltip(tooltip),
    )
}

fn busy_label(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(body_secondary(ui, text));
    });
}

/// "Evidencia: «cita»" tooltip.
fn evidence_tooltip(quote: &str) -> String {
    if quote.trim().is_empty() {
        "Escuchar este momento".to_string()
    } else {
        format!("Escuchar este momento: «{}»", quote.trim())
    }
}

/// One line of a result with its evidence link on the right.
fn evidence_row(
    ui: &mut egui::Ui,
    text: &str,
    ids: &[i64],
    quote: &str,
    data: &NotebookData,
    acts: &mut Vec<NbAction>,
) {
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let anchor = data.time_of(ids, quote);
        if let Some((segment, secs)) = anchor {
            if time_link(ui, secs, &evidence_tooltip(quote)).clicked() {
                acts.push(NbAction::Jump(data.recording_id, segment, Some(secs)));
            }
        }
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            let style = IconTextStyle::body(ui.visuals().text_color())
                .icon_color(palette(ui).text_secondary);
            let job = components::icon_text_job(icons::DOT_OUTLINE, text, &style);
            if anchor.is_some() {
                // First line centred on the "▷ mm:ss" link beside it.
                components::label_beside_target(ui, job);
            } else {
                let mut job = job;
                job.wrap.max_width = ui.available_width();
                ui.add(egui::Label::new(job).wrap(true));
            }
        });
    });
}

fn points_block(
    ui: &mut egui::Ui,
    heading: &str,
    points: &[EvidencePoint],
    data: &NotebookData,
    acts: &mut Vec<NbAction>,
) {
    if points.is_empty() {
        return;
    }
    ui.add_space(SPACE_8);
    ui.label(meta(ui, heading));
    for p in points {
        evidence_row(ui, &p.text, &p.segment_ids, &p.quote, data, acts);
    }
}

impl App {
    // ── Data, requests and the worker ────────────────────────────────────────

    /// Model for the AI results (`None` when the AI is off or has no model).
    pub(super) fn ai_model(&self) -> Option<String> {
        match self.settings.ai_provider() {
            AiProvider::Embedded => self
                .embedded_config()
                .map(|_| self.settings.embedded_model().id.to_string()),
            AiProvider::OpenAiCompatible => {
                let model = self.settings.openai_model.trim();
                (!model.is_empty()).then(|| model.to_string())
            }
            AiProvider::Ollama => {
                if !self.ollama_enabled {
                    return None;
                }
                // "Modelo para resúmenes" when it is installed, else the post-processing
                // model.
                let summary = self.settings.summary_model.trim();
                if !summary.is_empty() && self.ollama_models.iter().any(|m| m == summary) {
                    return Some(summary.to_string());
                }
                self.correction_model()
            }
        }
    }

    /// Model that corrects the transcript (the one chosen in Ajustes → IA).
    pub(super) fn correction_model(&self) -> Option<String> {
        if self.settings.ai_provider() != AiProvider::Ollama {
            return self.ai_model();
        }
        if !self.ollama_enabled {
            return None;
        }
        self.ollama_models
            .get(self.ollama_selected_index)
            .cloned()
            .or_else(|| {
                let saved = self.settings.ollama_model.trim();
                (!saved.is_empty()).then(|| saved.to_string())
            })
    }

    /// The chosen AI can be asked now (its model downloaded, its server reachable).
    pub(super) fn ai_ready(&self) -> bool {
        match self.settings.ai_provider() {
            AiProvider::Embedded => self.embedded_config().is_some(),
            AiProvider::Ollama => self.ollama_available,
            AiProvider::OpenAiCompatible => !self.settings.openai_model.trim().is_empty(),
        }
    }

    /// Why the chosen AI cannot be asked (plain Spanish).
    pub(super) fn ai_missing_reason(&self) -> &'static str {
        match self.settings.ai_provider() {
            AiProvider::Embedded => {
                "Para crear resúmenes, tareas y decisiones descarga un modelo de la IA \
                 integrada en Ajustes → IA. Solo hace falta una vez."
            }
            AiProvider::Ollama => {
                "Para crear resúmenes, tareas y decisiones necesitas la IA local (Ollama) \
                 instalada y en marcha."
            }
            AiProvider::OpenAiCompatible => {
                "Para crear resúmenes, tareas y decisiones elige el modelo del servidor local \
                 en Ajustes → IA."
            }
        }
    }

    /// The integrated AI's configuration when its model is downloaded.
    pub(super) fn embedded_config(&self) -> Option<EmbeddedConfig> {
        let model = self.settings.embedded_model();
        let path = self.models.installed_path(model)?.to_path_buf();
        Some(EmbeddedConfig::from_settings(&self.settings, path))
    }

    pub(super) fn worker_config(&self) -> WorkerConfig {
        let ai = self.ai_model();
        WorkerConfig {
            db_path: super::capture::db_path(),
            speech: Some(self.speech.clone() as std::sync::Arc<dyn crate::speech::SpeechRecognizer>),
            language: self.settings.language_default.clone(),
            correction_model: self.correction_model(),
            ai_model: ai,
            provider: Some(self.settings.ai_provider()),
            embedded: self.embedded_config(),
            server: ServerConfig {
                host: self.settings.openai_host.clone(),
                port: self.settings.openai_port,
                api_key: self.settings.openai_api_key.clone(),
                allow_remote: false,
            },
            ollama_host: self.settings.ollama_host.clone(),
            ollama_port: self.settings.ollama_port,
            allow_remote: self.settings.ollama_remote_allowed,
            prompts: self.prompts.clone(),
            context_tokens: (self.settings.ollama_context > 0)
                .then_some(self.settings.ollama_context as usize),
            timeout_secs: Some(self.settings.ollama_timeout_secs),
            auto_kinds: Some(
                self.settings
                    .auto_artifacts
                    .iter()
                    .filter_map(|k| ArtifactKind::from_key(k))
                    .collect(),
            ),
            glossary: self.settings.glossary.clone(),
        }
    }

    pub(super) fn wake_worker(&self) {
        if let Some(worker) = &self.worker {
            worker.wake();
        }
    }

    /// Queues one AI result of a recording.
    pub(super) fn request_artifact(&mut self, recording_id: i64, kind: ArtifactKind) {
        let Some(model) = self.ai_model() else {
            let reason = self.ai_missing_reason();
            self.show_error(reason);
            return;
        };
        let Some(db) = &self.db else {
            return;
        };
        let version = self.prompts.version(kind);
        match worker::request_artifact_version(db, recording_id, kind, &model, version) {
            Ok(Requested::UpToDate) => self.show_info(
                "Ya está al día: el texto y el modelo no han cambiado desde la última versión.",
            ),
            Ok(_) => {}
            Err(e) => {
                eprintln!("[notebook] no se pudo encolar: {e}");
                self.show_error("No se pudo preparar la petición. Inténtalo de nuevo.");
            }
        }
        self.nb.dirty = true;
        self.wake_worker();
    }

    /// "Transcribir ahora" / "Reintentar" for the text of a recording.
    pub(super) fn request_transcription(&mut self, recording_id: i64) {
        let Some(db) = &self.db else {
            return;
        };
        if let Err(e) = worker::request_transcription(db, recording_id) {
            eprintln!("[notebook] no se pudo encolar la transcripción: {e}");
            self.show_error("No se pudo preparar la transcripción. Inténtalo de nuevo.");
        }
        self.nb.dirty = true;
        self.wake_worker();
    }

    /// Stored results of `recording_id` (reloaded when something changed).
    fn notebook_data(&mut self, recording_id: i64) -> Option<NotebookData> {
        let stale = self.nb.dirty
            || self
                .nb
                .data
                .as_ref()
                .is_none_or(|d| d.recording_id != recording_id);
        if stale {
            self.nb.dirty = false;
            self.nb.data = match &self.db {
                Some(db) => match load_data(db, recording_id) {
                    Ok(data) => Some(data),
                    Err(e) => {
                        eprintln!("[notebook] no se pudieron leer los resultados: {e}");
                        None
                    }
                },
                None => None,
            };
            self.nb.voices_cache = None;
        }
        self.nb.data.take()
    }

    fn put_back(&mut self, data: NotebookData) {
        self.nb.data = Some(data);
    }

    /// Voice names of a recording (cached).
    pub(super) fn voice_names(&mut self, recording_id: i64) -> VoiceNames {
        if let Some((id, names)) = &self.nb.voices_cache {
            if *id == recording_id {
                return names.clone();
            }
        }
        let names = self
            .db
            .as_ref()
            .and_then(|db| voices::load(db.conn(), recording_id).ok())
            .unwrap_or_default();
        self.nb.voices_cache = Some((recording_id, names.clone()));
        names
    }

    /// Called when the detail of `entry` is shown: a pending jump to its evidence.
    pub(super) fn take_pending_jump(&mut self, entry: &RecordingEntry) {
        if let Some((rid, segment, secs)) = self.nb.pending_jump {
            if rid == entry.id {
                self.nb.pending_jump = None;
                self.jump_to(entry, segment, secs);
            }
        }
    }

    /// Opens the recording of a transcript search hit at its time.
    pub(super) fn open_text_hit(&mut self, hit: &search::LibraryHit) {
        self.nb.pending_jump = Some((hit.recording_id, hit.segment_id, hit.start_sec));
        self.show_recorder = false;
        self.show_trash = false;
        self.show_health = false;
        self.shell_view = super::ShellView::Library;
        self.select_recording(Some(hit.recording_id));
    }

    fn jump_to(&mut self, entry: &RecordingEntry, segment: i64, secs: f64) {
        self.nb.focus_segment = Some((entry.id, segment));
        self.nb.focus_scroll_pending = true;
        self.transcript_query.clear();
        self.detail_tab = DetailTab::Transcript;
        self.seek_to(entry, secs);
    }

    fn segment_time(&self, segment: i64) -> Option<f64> {
        self.db.as_ref().and_then(|db| {
            db.conn()
                .query_row(
                    "SELECT start_sec FROM transcript_segments WHERE id = ?1",
                    [segment],
                    |row| row.get(0),
                )
                .ok()
        })
    }

    pub(super) fn apply_nb_action(&mut self, entry: &RecordingEntry, action: NbAction) {
        match action {
            NbAction::Request(kind) => {
                self.nb.shown_version.remove(&kind);
                self.request_artifact(entry.id, kind);
            }
            NbAction::Transcribe => self.request_transcription(entry.id),
            NbAction::RetryJob(id) => {
                if let Some(db) = &self.db {
                    if let Err(e) = worker::retry_job(db, id) {
                        eprintln!("[notebook] no se pudo reintentar: {e}");
                    }
                }
                self.nb.dirty = true;
                self.wake_worker();
            }
            NbAction::CancelJob(id) => {
                let running = self
                    .worker
                    .as_ref()
                    .and_then(|w| w.activity())
                    .is_some_and(|a| a.job_id == id);
                if running {
                    if let Some(w) = &self.worker {
                        w.cancel(id);
                    }
                } else if let Some(db) = &self.db {
                    if let Err(e) = jobs::apply(db.conn(), id, JobEvent::Cancel) {
                        eprintln!("[notebook] no se pudo cancelar: {e}");
                    }
                }
                self.nb.dirty = true;
            }
            NbAction::TaskStatus(id, status) => {
                if let Some(db) = &self.db {
                    if let Err(e) = artifacts::set_action_status(db.conn(), id, status) {
                        eprintln!("[notebook] no se pudo cambiar la tarea: {e}");
                        self.show_error("No se pudo guardar el cambio de la tarea.");
                    }
                }
                self.nb.dirty = true;
            }
            NbAction::StartTaskEdit(task) => {
                self.nb.task_edit = Some(TaskEdit {
                    id: task.id,
                    owner: task.owner.unwrap_or_default(),
                    due: task.due_text.unwrap_or_default(),
                });
            }
            NbAction::CancelTaskEdit => self.nb.task_edit = None,
            NbAction::SaveTaskEdit => {
                if let (Some(edit), Some(db)) = (self.nb.task_edit.take(), &self.db) {
                    if let Err(e) = artifacts::set_action_details(
                        db.conn(),
                        edit.id,
                        Some(&edit.owner),
                        Some(&edit.due),
                    ) {
                        eprintln!("[notebook] no se pudo guardar la tarea: {e}");
                        self.show_error("No se pudo guardar la tarea.");
                    }
                }
                self.nb.dirty = true;
            }
            NbAction::Jump(rid, segment, secs) => {
                let secs = secs.or_else(|| self.segment_time(segment)).unwrap_or(0.0);
                if rid == entry.id {
                    self.jump_to(entry, segment, secs);
                } else {
                    self.nb.pending_jump = Some((rid, segment, secs));
                    self.select_recording(Some(rid));
                }
            }
            NbAction::ToggleVersions(kind) => {
                self.nb.versions_open = (self.nb.versions_open != Some(kind)).then_some(kind);
            }
            NbAction::ShowVersion(kind, id) => match id {
                Some(id) => {
                    self.nb.shown_version.insert(kind, id);
                }
                None => {
                    self.nb.shown_version.remove(&kind);
                }
            },
            NbAction::ExportTasks(format) => self.export_tasks(entry, format),
            NbAction::ExportJira(format) => self.export_jira(entry, format),
            NbAction::Ask => self.start_ask(entry),
            NbAction::PrepareFollowup(project) => {
                if let Some(db) = &self.db {
                    match followup::prepare(db, &project) {
                        Ok(agenda) => self.nb.followup = Some(agenda),
                        Err(e) => {
                            eprintln!("[notebook] no se pudo preparar el seguimiento: {e}");
                            self.show_error("No se pudo preparar el seguimiento.");
                        }
                    }
                }
            }
            NbAction::CloseFollowup => self.nb.followup = None,
            NbAction::SaveFollowup => {
                if let Some(agenda) = &self.nb.followup {
                    let text = followup::to_markdown(agenda);
                    self.save_export(entry, "seguimiento", "md", &text);
                }
            }
        }
    }

    fn export_tasks(&mut self, entry: &RecordingEntry, format: &str) {
        let Some(db) = &self.db else {
            return;
        };
        let tasks = artifacts::actions_for_recording(db.conn(), entry.id).unwrap_or_default();
        if tasks.is_empty() {
            self.show_info("Esta grabación todavía no tiene tareas que exportar.");
            return;
        }
        let times: HashMap<i64, f64> = db
            .get_segments_by_recording(entry.id)
            .unwrap_or_default()
            .iter()
            .map(|s| (s.id, s.start_sec))
            .collect();
        let (text, ext) = if format == "json" {
            (export::tasks_json(&tasks), "json")
        } else {
            let lookup = |id: i64| times.get(&id).copied();
            (
                export::tasks_csv(&tasks, display_title(entry), &lookup),
                "csv",
            )
        };
        self.save_export(entry, "tareas", ext, &text);
    }

    fn export_jira(&mut self, entry: &RecordingEntry, format: &str) {
        let Some(db) = &self.db else {
            return;
        };
        let jira: Option<Jira> = artifacts::latest(db.conn(), entry.id, ArtifactKind::Jira)
            .ok()
            .flatten()
            .filter(|a| a.valid)
            .and_then(|a| serde_json::from_value(a.json).ok());
        let Some(jira) = jira.filter(|j| !j.drafts.is_empty()) else {
            self.show_info("Primero crea los borradores para Jira.");
            return;
        };
        let source = display_title(entry).to_string();
        let (text, ext) = if format == "json" {
            (export::jira_json(&jira.drafts, &source), "json")
        } else {
            let columns = JiraColumns::parse(&self.settings.jira_columns);
            (export::jira_csv(&jira.drafts, &columns, &source), "csv")
        };
        self.save_export(entry, "jira", ext, &text);
    }

    // ── Ask ──────────────────────────────────────────────────────────────────

    fn start_ask(&mut self, entry: &RecordingEntry) {
        let question = self.nb.ask_query.trim().to_string();
        if question.is_empty() || self.nb.ask_pending.is_some() {
            return;
        }
        let Some(model) = self.ai_model() else {
            self.show_error(
                "Para preguntar activa la IA local y elige un modelo en Ajustes → IA local.",
            );
            return;
        };
        let scope = match self.nb.ask_scope {
            AskScope::Recording => Scope::Recording(entry.id),
            AskScope::Project => match entry.category.clone() {
                Some(category) => Scope::Project(category),
                None => Scope::Recording(entry.id),
            },
            AskScope::Library => Scope::Library,
        };
        let backend = self.worker.as_ref().map(|w| w.backend());
        let db_path = super::capture::db_path();
        let (tx, rx) = mpsc::channel();
        self.nb.ask_pending = Some((entry.id, rx));
        self.nb.ask_result = None;
        let ctx = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("notebook-ask".into())
            .spawn(move || {
                let result = run_ask(&db_path, backend, &model, &question, &scope);
                let _ = tx.send(result);
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        if spawned.is_err() {
            self.nb.ask_pending = None;
            self.show_error("No se pudo preparar la pregunta.");
        }
    }

    fn poll_ask(&mut self) {
        let Some((rid, rx)) = &self.nb.ask_pending else {
            return;
        };
        let rid = *rid;
        match rx.try_recv() {
            Ok(Ok(result)) => {
                self.nb.ask_pending = None;
                self.nb.ask_result = Some((rid, result));
            }
            Ok(Err(message)) => {
                self.nb.ask_pending = None;
                self.show_error(&message);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.nb.ask_pending = None,
        }
    }

    // ── Drawing ──────────────────────────────────────────────────────────────

    /// Job card under the header: text being created, failures, "Transcribir ahora".
    pub(super) fn notebook_status(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        acts: &mut Vec<NbAction>,
    ) {
        let Some(data) = self.notebook_data(entry.id) else {
            return;
        };
        let activity = self
            .worker
            .as_ref()
            .and_then(|w| w.activity())
            .filter(|a| a.recording_id == entry.id);
        let transcribe = data.job(Stage::Transcribe, None).cloned();
        let correct = data.job(Stage::Correct, None).cloned();
        let queued = data
            .jobs
            .values()
            .filter(|j| j.status == JobStatus::Queued)
            .count();
        let p = palette(ui);
        let show = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            components::card_frame(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui);
            });
            ui.add_space(SPACE_16);
        };
        if let Some(activity) = activity {
            show(ui, &mut |ui| {
                let label = activity.label();
                ui.label(body(&label).strong());
                ui.add_space(SPACE_8);
                if activity.progress >= 0 {
                    components::progress_bar(ui, activity.progress, p.action, &label);
                } else {
                    ui.spinner();
                }
                ui.add_space(SPACE_8);
                ui.horizontal_wrapped(|ui| {
                    if components::ghost_button(ui, Some(icons::X), "Cancelar").clicked() {
                        acts.push(NbAction::CancelJob(activity.job_id));
                    }
                    let more = if queued > 0 {
                        format!(" Después: {queued} en cola.")
                    } else {
                        String::new()
                    };
                    ui.label(meta(
                        ui,
                        format!("Puedes seguir usando Scrivano mientras tanto.{more}"),
                    ));
                });
            });
        } else if let Some(job) = transcribe
            .as_ref()
            .filter(|j| matches!(j.status, JobStatus::Failed | JobStatus::Cancelled))
        {
            show(ui, &mut |ui| {
                let text = match (&job.status, &job.error) {
                    (JobStatus::Cancelled, _) => {
                        "Cancelaste la transcripción. El audio está guardado.".to_string()
                    }
                    (_, Some(error)) => {
                        format!("El audio está guardado, pero no se pudo crear el texto. {error}")
                    }
                    _ => "El audio está guardado, pero no se pudo crear el texto.".to_string(),
                };
                components::callout(ui, NoticeKind::Error, &text);
                ui.add_space(SPACE_8);
                if components::secondary_button(ui, Some(icons::ARROW_CLOCKWISE), "Reintentar")
                    .clicked()
                {
                    acts.push(NbAction::RetryJob(job.id));
                }
            });
        } else if queued > 0 {
            show(ui, &mut |ui| {
                components::icon_text(
                    ui,
                    icons::HOURGLASS,
                    &format!(
                        "En cola: {queued} {} para esta grabación. Se harán en orden, sin \
                         interrumpir otras grabaciones.",
                        if queued == 1 { "trabajo" } else { "trabajos" }
                    ),
                    IconTextStyle::body(p.text_secondary),
                );
            });
        } else if !data.has_text && transcribe.is_none() {
            show(ui, &mut |ui| {
                components::callout(
                    ui,
                    NoticeKind::Info,
                    "Esta grabación todavía no tiene texto. Puedes crearlo ahora; el audio no \
                     se modifica.",
                );
                ui.add_space(SPACE_8);
                if components::primary_button(ui, Some(icons::TEXT_AA), "Transcribir ahora")
                    .clicked()
                {
                    acts.push(NbAction::Transcribe);
                }
            });
        } else if let Some(job) = correct.filter(|j| j.status == JobStatus::Failed) {
            show(ui, &mut |ui| {
                components::callout(
                    ui,
                    NoticeKind::Warning,
                    &format!(
                        "No se pudo corregir el texto con la IA local; se muestra el de la \
                         transcripción. {}",
                        job.error.as_deref().unwrap_or_default()
                    ),
                );
                ui.add_space(SPACE_8);
                if components::secondary_button(ui, Some(icons::ARROW_CLOCKWISE), "Reintentar")
                    .clicked()
                {
                    acts.push(NbAction::RetryJob(job.id));
                }
            });
        }
        self.put_back(data);
        self.poll_ask();
        if self.nb.ask_pending.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// The row shown for `kind`: an older version the user chose, or the latest.
    fn shown_row<'a>(&self, data: &'a NotebookData, kind: ArtifactKind) -> Option<&'a ArtifactRow> {
        match self.nb.shown_version.get(&kind) {
            Some(id) => data
                .versions
                .get(&kind)
                .and_then(|v| v.iter().find(|a| a.id == *id))
                .or_else(|| data.latest.get(&kind)),
            None => data.latest.get(&kind),
        }
    }

    /// Job state of `kind`: running / queued / failed. Returns `true` when busy.
    fn kind_job_state(
        &self,
        ui: &mut egui::Ui,
        data: &NotebookData,
        kind: ArtifactKind,
        acts: &mut Vec<NbAction>,
    ) -> bool {
        let Some(job) = data.job(stage_of(kind), Some(kind.key())) else {
            return false;
        };
        match job.status {
            JobStatus::Running => {
                let pct = self
                    .worker
                    .as_ref()
                    .and_then(|w| w.activity())
                    .filter(|a| a.job_id == job.id)
                    .map(|a| a.progress)
                    .unwrap_or(-1);
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    let text = if pct >= 0 {
                        format!("Creando «{}» con la IA local… {pct} %", kind.label())
                    } else {
                        format!("Creando «{}» con la IA local…", kind.label())
                    };
                    ui.label(body_secondary(ui, text));
                    if components::ghost_button(ui, Some(icons::X), "Cancelar").clicked() {
                        acts.push(NbAction::CancelJob(job.id));
                    }
                });
                true
            }
            JobStatus::Queued => {
                ui.horizontal_wrapped(|ui| {
                    components::icon_text(
                        ui,
                        icons::HOURGLASS,
                        &format!("«{}» está en cola.", kind.label()),
                        IconTextStyle::body(palette(ui).text_secondary),
                    );
                    if components::ghost_button(ui, Some(icons::X), "Cancelar").clicked() {
                        acts.push(NbAction::CancelJob(job.id));
                    }
                });
                true
            }
            JobStatus::Failed => {
                let message = format!(
                    "No se pudo crear «{}». {}",
                    kind.label(),
                    job.error.as_deref().unwrap_or_default()
                );
                components::callout(ui, NoticeKind::Error, &message);
                ui.add_space(SPACE_4);
                if components::secondary_button(ui, Some(icons::ARROW_CLOCKWISE), "Reintentar")
                    .clicked()
                {
                    acts.push(NbAction::RetryJob(job.id));
                }
                ui.add_space(SPACE_8);
                false
            }
            JobStatus::Cancelled | JobStatus::Done => false,
        }
    }

    /// Version line, staleness, validation warnings and the versions list.
    fn artifact_meta(
        &self,
        ui: &mut egui::Ui,
        data: &NotebookData,
        row: &ArtifactRow,
        acts: &mut Vec<NbAction>,
    ) {
        let p = palette(ui);
        let kind = row.kind;
        let count = data.versions.get(&kind).map_or(0, Vec::len);
        ui.horizontal_wrapped(|ui| {
            if row.stale {
                components::status_badge(ui, "Desactualizado", p.warning);
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, "Regenerar")
                            .icon(icons::ARROWS_CLOCKWISE)
                            .tooltip("La transcripción cambió después de crear este resultado"),
                    )
                    .clicked()
                {
                    acts.push(NbAction::Request(kind));
                }
            }
            let older = self.nb.shown_version.contains_key(&kind);
            let date = row.created_at.get(..16).unwrap_or(&row.created_at);
            ui.label(meta(
                ui,
                format!("Versión {} · {} · {}", row.revision, date, row.model),
            ));
            if count > 1
                && components::ghost_button(
                    ui,
                    Some(icons::CLOCK_COUNTER_CLOCKWISE),
                    "Ver versiones",
                )
                .clicked()
            {
                acts.push(NbAction::ToggleVersions(kind));
            }
            if older
                && components::ghost_button(ui, Some(icons::ARROW_U_UP_LEFT), "Ver la última")
                    .clicked()
            {
                acts.push(NbAction::ShowVersion(kind, None));
            }
        });
        if self.nb.versions_open == Some(kind) {
            if let Some(versions) = data.versions.get(&kind) {
                ui.add_space(SPACE_4);
                for v in versions {
                    ui.horizontal_wrapped(|ui| {
                        let mut notes = Vec::new();
                        if v.stale {
                            notes.push("desactualizada");
                        }
                        if !v.valid {
                            notes.push("borrador no válido");
                        }
                        let notes = if notes.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", notes.join(", "))
                        };
                        let date = v.created_at.get(..16).unwrap_or(&v.created_at);
                        ui.label(meta(
                            ui,
                            format!("Versión {} · {} · {}{}", v.revision, date, v.model, notes),
                        ));
                        let current = self
                            .nb
                            .shown_version
                            .get(&kind)
                            .copied()
                            .unwrap_or(data.latest.get(&kind).map_or(-1, |l| l.id))
                            == v.id;
                        if !current
                            && components::ghost_button(ui, Some(icons::EYE), "Ver").clicked()
                        {
                            acts.push(NbAction::ShowVersion(kind, Some(v.id)));
                        }
                    });
                }
            }
        }
        if !row.valid {
            ui.add_space(SPACE_4);
            components::callout(
                ui,
                NoticeKind::Warning,
                "Borrador no válido: la respuesta de la IA local no se pudo comprobar con la \
                 transcripción, así que no se usa como resultado.",
            );
            for issue in row.issues.iter().take(5) {
                ui.label(meta(ui, issue));
            }
            if components::secondary_button(ui, Some(icons::ARROW_CLOCKWISE), "Reintentar")
                .clicked()
            {
                acts.push(NbAction::Request(kind));
            }
        } else if !row.warnings.is_empty() {
            components::collapsible(
                ui,
                ("artifact_warnings", row.id),
                meta(
                    ui,
                    format!("Ajustes de la comprobación ({})", row.warnings.len()),
                ),
                false,
                |ui| {
                    for w in &row.warnings {
                        ui.label(meta(ui, w));
                    }
                },
            );
        }
    }

    /// Empty state of a kind with "Crear" (or why it can't be created).
    fn create_prompt(
        &mut self,
        ui: &mut egui::Ui,
        data: &NotebookData,
        kind: ArtifactKind,
        message: &str,
        create: &str,
        acts: &mut Vec<NbAction>,
    ) {
        if self.kind_job_state(ui, data, kind, acts) {
            return;
        }
        ui.label(body_secondary(ui, message));
        ui.add_space(SPACE_8);
        if !data.has_text {
            ui.label(meta(ui, "Hace falta el texto de la grabación."));
            return;
        }
        if self.ai_model().is_none() {
            ui.label(meta(
                ui,
                "Activa la IA local (Ollama) y elige un modelo en Ajustes → IA local.",
            ));
            if components::secondary_button(ui, Some(icons::GEAR), "Ver ajustes de IA").clicked() {
                self.shell_view = super::ShellView::Settings;
                self.settings_section = super::SettingsSection::Ollama;
            }
            return;
        }
        if components::primary_button(ui, Some(icons::SPARKLE), create).clicked() {
            acts.push(NbAction::Request(kind));
        }
    }

    /// Recordings summarised by older versions (free text, no evidence): offer to create
    /// the structured notes with links to each moment.
    pub(super) fn legacy_notes_banner(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        acts: &mut Vec<NbAction>,
    ) {
        let has_text = self
            .notebook_data(entry.id)
            .map(|d| {
                let has = d.has_text;
                self.put_back(d);
                has
            })
            .unwrap_or(false);
        let ai = self.ai_model().is_some();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::SPARKLE, "Notas de una versión anterior");
            ui.label(body_secondary(
                ui,
                "Este resumen se hizo con una versión anterior de Scrivano y no enlaza cada \
                 idea con su momento del audio. Puedes generar las notas nuevas: resumen, \
                 tareas y decisiones con enlaces.",
            ));
            ui.add_space(SPACE_8);
            let tooltip = if !has_text {
                "Hace falta el texto de la grabación"
            } else if !ai {
                "Activa la IA local y elige un modelo en Ajustes → IA"
            } else {
                "Crear resumen, tareas y decisiones con la IA local"
            };
            if ui
                .add(
                    ActionButton::new(ButtonKind::Secondary, "Generar notas")
                        .icon(icons::SPARKLE)
                        .enabled(has_text && ai)
                        .tooltip(tooltip),
                )
                .clicked()
            {
                for kind in worker::AUTO_KINDS {
                    acts.push(NbAction::Request(kind));
                }
            }
        });
        ui.add_space(SPACE_12);
    }

    /// Resumen tab. Returns `false` when there is nothing structured yet and the legacy
    /// free-text summaries should be shown instead.
    pub(super) fn notebook_summary_tab(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        has_legacy: bool,
        acts: &mut Vec<NbAction>,
    ) -> bool {
        let Some(data) = self.notebook_data(entry.id) else {
            return false;
        };
        let structured = data.latest.contains_key(&ArtifactKind::Executive)
            || data.latest.contains_key(&ArtifactKind::Complete)
            || data
                .job(stage_of(ArtifactKind::Executive), Some("executive"))
                .is_some();
        if !structured && has_legacy {
            self.put_back(data);
            return false;
        }

        components::segmented(
            ui,
            &mut self.summary_variant,
            &[
                (SummaryVariant::Executive, "Ejecutivo"),
                (SummaryVariant::Complete, "Completo"),
            ],
        );
        ui.add_space(SPACE_12);
        match self.summary_variant {
            SummaryVariant::Executive => self.executive_card(ui, &data, acts),
            SummaryVariant::Complete => self.complete_card(ui, &data, acts),
        }
        ui.add_space(SPACE_12);
        self.next_steps_card(ui, &data, acts);
        ui.add_space(SPACE_12);
        self.decisions_summary_card(ui, &data, acts);
        ui.add_space(SPACE_12);
        self.ask_card(ui, entry, acts);
        if let Some(category) = entry.category.clone() {
            ui.add_space(SPACE_12);
            self.followup_card(ui, &category, acts);
        }
        self.put_back(data);
        true
    }

    fn executive_card(&mut self, ui: &mut egui::Ui, data: &NotebookData, acts: &mut Vec<NbAction>) {
        let kind = ArtifactKind::Executive;
        let row = self.shown_row(data, kind).cloned();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(row) = row else {
                components::card_title(ui, icons::FILE_TEXT, "Resumen ejecutivo");
                self.create_prompt(
                    ui,
                    data,
                    kind,
                    "La IA local puede leer la transcripción y escribir un resumen breve con \
                     enlaces a cada momento. Todo se hace en tu equipo.",
                    "Crear resumen",
                    acts,
                );
                return;
            };
            components::collapsible(
                ui,
                ("nb_executive", data.recording_id),
                section(format!("{}  Resumen ejecutivo", icons::FILE_TEXT)),
                true,
                |ui| {
                    self.kind_job_state(ui, data, kind, acts);
                    self.artifact_meta(ui, data, &row, acts);
                    if !row.valid {
                        return;
                    }
                    let Ok(exec) = serde_json::from_value::<Executive>(row.json.clone()) else {
                        return;
                    };
                    if let Some(objective) = &exec.objective {
                        ui.add_space(SPACE_8);
                        ui.add(egui::Label::new(body(objective).strong()).wrap(true));
                    }
                    points_block(ui, "Puntos principales", &exec.points, data, acts);
                    points_block(ui, "Acuerdos", &exec.agreements, data, acts);
                    points_block(ui, "Riesgos", &exec.risks, data, acts);
                    if let Some(next) = &exec.next_step {
                        points_block(ui, "Próximo paso", std::slice::from_ref(next), data, acts);
                    }
                    ui.add_space(SPACE_8);
                    if components::ghost_button(ui, Some(icons::COPY), "Copiar").clicked() {
                        ui.output_mut(|o| o.copied_text = executive_text(&exec));
                    }
                },
            );
        });
    }

    fn complete_card(&mut self, ui: &mut egui::Ui, data: &NotebookData, acts: &mut Vec<NbAction>) {
        let kind = ArtifactKind::Complete;
        let row = self.shown_row(data, kind).cloned();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::ARTICLE, "Resumen completo");
            let Some(row) = row else {
                self.create_prompt(
                    ui,
                    data,
                    kind,
                    "Un resumen por temas, en orden, con lo que se habló, las alternativas, \
                     los acuerdos y las preguntas abiertas.",
                    "Crear resumen completo",
                    acts,
                );
                return;
            };
            self.kind_job_state(ui, data, kind, acts);
            self.artifact_meta(ui, data, &row, acts);
            if !row.valid {
                return;
            }
            let Ok(complete) = serde_json::from_value::<Complete>(row.json.clone()) else {
                return;
            };
            for chapter in &complete.chapters {
                ui.add_space(SPACE_12);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if let Some((segment, secs)) = data.time_of(&[chapter.start_segment_id], "") {
                        if time_link(ui, secs, "Escuchar desde aquí").clicked() {
                            acts.push(NbAction::Jump(data.recording_id, segment, Some(secs)));
                        }
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        let style = IconTextStyle::body(ui.visuals().text_color());
                        let job = components::icon_text_job("", &chapter.title, &style);
                        components::label_beside_target(ui, job);
                    });
                });
                ui.add(egui::Label::new(body(&chapter.discussion)).wrap(true));
                for (heading, list) in [
                    ("Alternativas", &chapter.alternatives),
                    ("Acuerdos", &chapter.agreements),
                    ("Preguntas abiertas", &chapter.open_questions),
                ] {
                    if !list.is_empty() {
                        ui.label(meta(ui, heading));
                        for item in list {
                            ui.add(
                                egui::Label::new(body_secondary(ui, format!("- {item}")))
                                    .wrap(true),
                            );
                        }
                    }
                }
            }
        });
    }

    fn task_meta_line(
        ui: &mut egui::Ui,
        task: &ActionRow,
        data: &NotebookData,
        acts: &mut Vec<NbAction>,
    ) {
        let p = palette(ui);
        // One band as tall as the time link, everything centred on it: the 13 pt meta
        // labels used to sit at the top while the link sat lower.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), MIN_TARGET),
            Layout::left_to_right(Align::Center),
            |ui| {
                let style = IconTextStyle::meta(p.text_secondary);
                components::icon_text(
                    ui,
                    icons::USER,
                    task.owner.as_deref().unwrap_or("Sin responsable"),
                    style.clone(),
                );
                components::icon_text_separator(ui, &style);
                match task_due_label(task) {
                    Some(due) => {
                        let tooltip = match (&task.due_text, task.due_date) {
                            (Some(text), Some(_)) => format!("Se dijo «{text}». Ir al momento"),
                            _ => "Ir al momento en que se dijo".to_string(),
                        };
                        let link = ui.add(
                            ActionButton::new(ButtonKind::Ghost, &due)
                                .icon(icons::CALENDAR_BLANK)
                                .tooltip(&tooltip),
                        );
                        if link.clicked() {
                            if let Some((segment, secs)) =
                                data.time_of(&task.segment_ids, &task.quote)
                            {
                                acts.push(NbAction::Jump(data.recording_id, segment, Some(secs)));
                            }
                        }
                    }
                    None => {
                        components::icon_text(
                            ui,
                            icons::CALENDAR_BLANK,
                            "Sin fecha",
                            style.clone(),
                        );
                    }
                }
                if let Some((segment, secs)) = data.time_of(&task.segment_ids, &task.quote) {
                    if time_link(ui, secs, &evidence_tooltip(&task.quote)).clicked() {
                        acts.push(NbAction::Jump(data.recording_id, segment, Some(secs)));
                    }
                }
            },
        );
    }

    /// "Próximos pasos": tasks with checkbox, owner and due date.
    fn next_steps_card(
        &mut self,
        ui: &mut egui::Ui,
        data: &NotebookData,
        acts: &mut Vec<NbAction>,
    ) {
        let p = palette(ui);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::CHECK_CIRCLE, "Próximos pasos");
            let open: Vec<&ActionRow> = data
                .actions
                .iter()
                .filter(|t| t.status != TaskStatus::Descartada)
                .collect();
            if open.is_empty() {
                if data.latest.contains_key(&ArtifactKind::Tasks) {
                    self.kind_job_state(ui, data, ArtifactKind::Tasks, acts);
                    ui.label(body_secondary(
                        ui,
                        "No se encontraron tareas en esta reunión.",
                    ));
                } else {
                    self.create_prompt(
                        ui,
                        data,
                        ArtifactKind::Tasks,
                        "La IA local puede buscar las tareas, quién se encarga y para cuándo.",
                        "Buscar tareas",
                        acts,
                    );
                }
                return;
            }
            for task in open {
                ui.add_space(SPACE_4);
                ui.horizontal_top(|ui| {
                    let mut done = task.status == TaskStatus::Hecha;
                    let tooltip = if done {
                        "Marcar como pendiente"
                    } else {
                        "Marcar como hecha"
                    };
                    if components::checkbox(ui, &mut done, "")
                        .on_hover_text(tooltip)
                        .changed()
                    {
                        let status = if done {
                            TaskStatus::Hecha
                        } else {
                            TaskStatus::Aceptada
                        };
                        acts.push(NbAction::TaskStatus(task.id, status));
                    }
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            let text = if task.status == TaskStatus::Hecha {
                                body(&task.title).strikethrough()
                            } else {
                                body(&task.title)
                            };
                            ui.add(egui::Label::new(text).wrap(true));
                            if task.status == TaskStatus::Sugerida {
                                components::status_badge(ui, "Sugerida", p.info);
                            }
                        });
                        Self::task_meta_line(ui, task, data, acts);
                    });
                });
            }
            ui.add_space(SPACE_4);
            if components::ghost_button(ui, Some(icons::ARROW_RIGHT), "Ver todas las tareas")
                .clicked()
            {
                self.detail_tab = DetailTab::Tasks;
            }
        });
    }

    fn decisions_summary_card(
        &mut self,
        ui: &mut egui::Ui,
        data: &NotebookData,
        acts: &mut Vec<NbAction>,
    ) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let row = data
                .latest
                .get(&ArtifactKind::Decisions)
                .filter(|r| r.valid);
            let decisions: Option<Decisions> =
                row.and_then(|r| serde_json::from_value(r.json.clone()).ok());
            let Some(decisions) = decisions else {
                components::card_title(ui, icons::GAVEL, "Decisiones");
                self.create_prompt(
                    ui,
                    data,
                    ArtifactKind::Decisions,
                    "La IA local puede reunir lo que se decidió y lo que solo se propuso.",
                    "Buscar decisiones",
                    acts,
                );
                return;
            };
            let count = decisions.decisions.len();
            components::collapsible(
                ui,
                ("nb_decisions", data.recording_id),
                section(format!("{}  Decisiones ({count})", icons::GAVEL)),
                true,
                |ui| {
                    if count == 0 {
                        ui.label(body_secondary(
                            ui,
                            "No se tomaron decisiones en esta reunión.",
                        ));
                    }
                    for state in [DecisionState::Confirmada, DecisionState::Propuesta] {
                        let items: Vec<_> = decisions
                            .decisions
                            .iter()
                            .filter(|d| d.state == state)
                            .collect();
                        if items.is_empty() {
                            continue;
                        }
                        ui.add_space(SPACE_4);
                        ui.label(meta(ui, state.label()));
                        for d in items {
                            evidence_row(ui, &d.text, &d.segment_ids, &d.quote, data, acts);
                        }
                    }
                    if components::ghost_button(
                        ui,
                        Some(icons::ARROW_RIGHT),
                        "Ver todas las decisiones",
                    )
                    .clicked()
                    {
                        self.detail_tab = DetailTab::Decisions;
                    }
                },
            );
        });
    }

    /// "Pregunta a esta reunión…" with the scope, the answer and its sources.
    fn ask_card(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry, acts: &mut Vec<NbAction>) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let pending = self.nb.ask_pending.is_some();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_send = !pending && !self.nb.ask_query.trim().is_empty();
                    let send = ui.add(
                        ActionButton::new(ButtonKind::Primary, "")
                            .icon(icons::PAPER_PLANE_RIGHT)
                            .accessible("Preguntar")
                            .tooltip("Preguntar")
                            .enabled(can_send),
                    );
                    let category = entry.category.clone();
                    let scope_label = match self.nb.ask_scope {
                        AskScope::Recording => "Esta reunión".to_string(),
                        AskScope::Project => format!(
                            "Proyecto «{}»",
                            category.as_deref().unwrap_or("sin categoría")
                        ),
                        AskScope::Library => "Toda la biblioteca".to_string(),
                    };
                    components::combo_box(ui, "nb_ask_scope", scope_label, MENU_WIDTH, |ui| {
                        if components::combo_option(
                            ui,
                            self.nb.ask_scope == AskScope::Recording,
                            "Esta reunión",
                        )
                        .clicked()
                        {
                            self.nb.ask_scope = AskScope::Recording;
                        }
                        if let Some(category) = &category {
                            if components::combo_option(
                                ui,
                                self.nb.ask_scope == AskScope::Project,
                                format!("Proyecto «{category}»"),
                            )
                            .clicked()
                            {
                                self.nb.ask_scope = AskScope::Project;
                            }
                        }
                        if components::combo_option(
                            ui,
                            self.nb.ask_scope == AskScope::Library,
                            "Toda la biblioteca",
                        )
                        .clicked()
                        {
                            self.nb.ask_scope = AskScope::Library;
                        }
                    });
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.nb.ask_query)
                            .margin(egui::vec2(SPACE_8, SPACE_8))
                            .hint_text("Pregunta a esta reunión…")
                            .desired_width(ui.available_width()),
                    );
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (send.clicked() || enter) && can_send {
                        acts.push(NbAction::Ask);
                    }
                });
            });
            if self.nb.ask_scope == AskScope::Project && entry.category.is_none() {
                self.nb.ask_scope = AskScope::Recording;
            }
            if pending {
                ui.add_space(SPACE_8);
                busy_label(ui, "Buscando en las reuniones y preguntando a la IA local…");
            }
            let Some((rid, result)) = self.nb.ask_result.clone() else {
                return;
            };
            if rid != entry.id {
                return;
            }
            ui.add_space(SPACE_12);
            if !result.found {
                components::callout(ui, NoticeKind::Info, NOT_FOUND);
                return;
            }
            ui.add(egui::Label::new(body(&result.answer)).wrap(true));
            ui.add_space(SPACE_8);
            ui.label(meta(ui, "Fuentes"));
            ui.horizontal_wrapped(|ui| {
                for c in &result.citations {
                    let label = if c.recording_id == entry.id {
                        format_offset(c.start_sec)
                    } else {
                        format!("{} · {}", c.recording_title, format_offset(c.start_sec))
                    };
                    if ui
                        .add(
                            ActionButton::new(ButtonKind::Ghost, &label)
                                .icon(icons::PLAY)
                                .tooltip("Ir a este momento"),
                        )
                        .clicked()
                    {
                        acts.push(NbAction::Jump(
                            c.recording_id,
                            c.segment_id,
                            Some(c.start_sec),
                        ));
                    }
                }
            });
            ui.add_space(SPACE_8);
            if components::secondary_button(ui, Some(icons::COPY), "Copiar respuesta").clicked() {
                ui.output_mut(|o| o.copied_text = result.copy_text());
            }
        });
    }

    fn followup_card(&mut self, ui: &mut egui::Ui, category: &str, acts: &mut Vec<NbAction>) {
        let agenda = self
            .nb
            .followup
            .clone()
            .filter(|a| crate::recording_filter::same_category(&a.project, category));
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(agenda) = agenda else {
                components::card_title(ui, icons::CALENDAR_CHECK, "Seguimiento del proyecto");
                ui.label(body_secondary(
                    ui,
                    format!(
                        "Reúne las tareas confirmadas que siguen pendientes, las decisiones que \
                         cambiaron y lo que quedó abierto en las reuniones de «{category}»."
                    ),
                ));
                ui.add_space(SPACE_8);
                if components::secondary_button(
                    ui,
                    Some(icons::LIST_CHECKS),
                    "Preparar seguimiento",
                )
                .clicked()
                {
                    acts.push(NbAction::PrepareFollowup(category.to_string()));
                }
                return;
            };
            components::card_title(
                ui,
                icons::CALENDAR_CHECK,
                &format!("Seguimiento · {}", agenda.project),
            );
            ui.label(meta(
                ui,
                format!(
                    "Borrador a partir de {} reuniones. Nada se da por cerrado solo: revisa cada \
                     punto.",
                    agenda.meetings
                ),
            ));
            if agenda.items.is_empty() {
                ui.add_space(SPACE_8);
                ui.label(body_secondary(
                    ui,
                    "No hay nada pendiente en este proyecto.",
                ));
            }
            let mut last_kind = None;
            for item in &agenda.items {
                if last_kind != Some(item.kind) {
                    last_kind = Some(item.kind);
                    ui.add_space(SPACE_8);
                    ui.label(meta(ui, item.kind.label()));
                }
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if let Some(segment) = item.source.segment_id {
                        let date = item
                            .source
                            .created_at
                            .get(..10)
                            .unwrap_or(&item.source.created_at);
                        let label = format!("{} · {}", item.source.recording_title, date);
                        if ui
                            .add(
                                ActionButton::new(ButtonKind::Ghost, &label)
                                    .icon(icons::PLAY)
                                    .tooltip("Ir al momento en esa reunión"),
                            )
                            .clicked()
                        {
                            acts.push(NbAction::Jump(item.source.recording_id, segment, None));
                        }
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.add(egui::Label::new(body(&item.topic)).wrap(true));
                        if let Some(detail) = &item.detail {
                            ui.add(egui::Label::new(meta(ui, detail)).wrap(true));
                        }
                    });
                });
            }
            ui.add_space(SPACE_8);
            ui.horizontal_wrapped(|ui| {
                if components::secondary_button(ui, Some(icons::COPY), "Copiar agenda").clicked() {
                    ui.output_mut(|o| o.copied_text = followup::to_markdown(&agenda));
                }
                if components::ghost_button(
                    ui,
                    Some(icons::DOWNLOAD_SIMPLE),
                    "Guardar como Markdown",
                )
                .clicked()
                {
                    acts.push(NbAction::SaveFollowup);
                }
                if components::ghost_button(ui, None, "Cerrar").clicked() {
                    acts.push(NbAction::CloseFollowup);
                }
            });
        });
    }

    /// "Tareas" tab: every task by state, with confirm/discard, editing and exports.
    pub(super) fn notebook_tasks_tab(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        acts: &mut Vec<NbAction>,
    ) {
        let Some(data) = self.notebook_data(entry.id) else {
            return;
        };
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                components::menu_button(
                    ui,
                    icons::EXPORT,
                    "Exportar",
                    "Exportar las tareas",
                    |ui| {
                        ui.label(meta(ui, "Tareas"));
                        for (format, label) in [
                            ("csv", "Hoja de cálculo (.csv)"),
                            ("json", "Datos JSON (.json)"),
                        ] {
                            if components::menu_item(ui, icons::FILE_TEXT, label).clicked() {
                                acts.push(NbAction::ExportTasks(format));
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        ui.label(meta(ui, "Borradores para Jira (no se publica nada)"));
                        for (format, label) in [
                            ("csv", "Importación de Jira (.csv)"),
                            ("json", "Datos JSON (.json)"),
                        ] {
                            if components::menu_item(ui, icons::KANBAN, label).clicked() {
                                acts.push(NbAction::ExportJira(format));
                                ui.close_menu();
                            }
                        }
                    },
                );
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(section(format!("{}  Tareas", icons::CHECK_CIRCLE)));
                });
            });
        });
        ui.add_space(SPACE_8);
        if let Some(row) = self.shown_row(&data, ArtifactKind::Tasks).cloned() {
            self.kind_job_state(ui, &data, ArtifactKind::Tasks, acts);
            self.artifact_meta(ui, &data, &row, acts);
        }
        if data.actions.is_empty() {
            components::card_frame(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.create_prompt(
                    ui,
                    &data,
                    ArtifactKind::Tasks,
                    "Todavía no hay tareas. La IA local puede buscarlas en la conversación; tú \
                     decides cuáles se confirman.",
                    "Buscar tareas",
                    acts,
                );
            });
        }
        for status in TaskStatus::ALL {
            let items: Vec<&ActionRow> =
                data.actions.iter().filter(|t| t.status == status).collect();
            if items.is_empty() {
                continue;
            }
            ui.add_space(SPACE_12);
            let heading = match status {
                TaskStatus::Sugerida => "Sugeridas por la IA: revísalas y confirma",
                TaskStatus::Aceptada => "Confirmadas",
                TaskStatus::Hecha => "Hechas",
                TaskStatus::Descartada => "Descartadas",
            };
            ui.label(meta(ui, format!("{heading} ({})", items.len())));
            for task in items {
                ui.add_space(SPACE_4);
                components::card_frame(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.task_card(ui, task, &data, acts);
                });
            }
        }
        ui.add_space(SPACE_16);
        self.jira_section(ui, &data, acts);
        self.put_back(data);
    }

    fn task_card(
        &mut self,
        ui: &mut egui::Ui,
        task: &ActionRow,
        data: &NotebookData,
        acts: &mut Vec<NbAction>,
    ) {
        ui.add(egui::Label::new(body(&task.title).strong()).wrap(true));
        let editing = self.nb.task_edit.as_ref().is_some_and(|e| e.id == task.id);
        if editing {
            if let Some(edit) = self.nb.task_edit.as_mut() {
                ui.add_space(SPACE_4);
                components::field_label(ui, "Responsable");
                ui.add(
                    egui::TextEdit::singleline(&mut edit.owner)
                        .margin(egui::vec2(SPACE_8, SPACE_8))
                        .hint_text("Nombre")
                        .desired_width(FIELD_MAX_WIDTH.min(ui.available_width())),
                );
                components::field_label_help(
                    ui,
                    "Fecha",
                    "Escribe la fecha como se dijo («el viernes») o como 24/10/2026. Se calcula \
                     a partir del día de la reunión.",
                );
                ui.add(
                    egui::TextEdit::singleline(&mut edit.due)
                        .margin(egui::vec2(SPACE_8, SPACE_8))
                        .hint_text("Por ejemplo: el viernes")
                        .desired_width(FIELD_MAX_WIDTH.min(ui.available_width())),
                );
                ui.add_space(SPACE_8);
                ui.horizontal(|ui| {
                    if components::primary_button(ui, Some(icons::CHECK), "Guardar").clicked() {
                        acts.push(NbAction::SaveTaskEdit);
                    }
                    if components::ghost_button(ui, None, "Cancelar").clicked() {
                        acts.push(NbAction::CancelTaskEdit);
                    }
                });
            }
        } else {
            Self::task_meta_line(ui, task, data, acts);
        }
        if !task.quote.trim().is_empty() {
            ui.add(egui::Label::new(meta(ui, format!("«{}»", task.quote.trim()))).wrap(true));
        }
        if editing {
            return;
        }
        ui.add_space(SPACE_4);
        ui.horizontal_wrapped(|ui| {
            let status = |s| NbAction::TaskStatus(task.id, s);
            match task.status {
                TaskStatus::Sugerida => {
                    if components::primary_button(ui, Some(icons::CHECK), "Confirmar").clicked() {
                        acts.push(status(TaskStatus::Aceptada));
                    }
                    if components::ghost_button(ui, Some(icons::X), "Descartar").clicked() {
                        acts.push(status(TaskStatus::Descartada));
                    }
                }
                TaskStatus::Aceptada => {
                    if components::secondary_button(
                        ui,
                        Some(icons::CHECK_CIRCLE),
                        "Marcar como hecha",
                    )
                    .clicked()
                    {
                        acts.push(status(TaskStatus::Hecha));
                    }
                    if components::ghost_button(ui, Some(icons::X), "Descartar").clicked() {
                        acts.push(status(TaskStatus::Descartada));
                    }
                }
                TaskStatus::Hecha => {
                    if components::ghost_button(ui, Some(icons::ARROW_U_UP_LEFT), "Reabrir")
                        .clicked()
                    {
                        acts.push(status(TaskStatus::Aceptada));
                    }
                }
                TaskStatus::Descartada => {
                    if components::ghost_button(ui, Some(icons::ARROW_U_UP_LEFT), "Recuperar")
                        .clicked()
                    {
                        acts.push(status(TaskStatus::Sugerida));
                    }
                }
            }
            if components::ghost_button(ui, Some(icons::PENCIL_SIMPLE), "Editar").clicked() {
                acts.push(NbAction::StartTaskEdit(task.clone()));
            }
        });
    }

    fn jira_section(&mut self, ui: &mut egui::Ui, data: &NotebookData, acts: &mut Vec<NbAction>) {
        let row = self.shown_row(data, ArtifactKind::Jira).cloned();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::KANBAN, "Borradores para Jira");
            let Some(row) = row else {
                self.create_prompt(
                    ui,
                    data,
                    ArtifactKind::Jira,
                    "Borradores de incidencias con criterios de aceptación. No se publica \
                     nada: los exportas y los importas tú.",
                    "Crear borradores para Jira",
                    acts,
                );
                return;
            };
            self.kind_job_state(ui, data, ArtifactKind::Jira, acts);
            self.artifact_meta(ui, data, &row, acts);
            if row.valid {
                if let Ok(jira) = serde_json::from_value::<Jira>(row.json.clone()) {
                    for d in &jira.drafts {
                        ui.add_space(SPACE_8);
                        evidence_row(
                            ui,
                            &format!("{} · {}", d.issue_type, d.summary),
                            &d.segment_ids,
                            &d.quote,
                            data,
                            acts,
                        );
                        for c in &d.acceptance_criteria {
                            let mark = if c.suggested {
                                " (sugerido por la IA)"
                            } else {
                                ""
                            };
                            ui.label(meta(ui, format!("- {}{mark}", c.text)));
                        }
                    }
                }
            }
            ui.add_space(SPACE_8);
            components::field_label_help(
                ui,
                "Columnas del CSV",
                "Nombres de las columnas de resumen, tipo, descripción y etiquetas, separados \
                 por comas, como los espera tu importador de Jira.",
            );
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.settings.jira_columns)
                    .margin(egui::vec2(SPACE_8, SPACE_8))
                    .desired_width(FIELD_MAX_WIDTH.min(ui.available_width())),
            );
            if field.lost_focus() {
                self.save_settings();
            }
        });
    }

    /// "Decisiones" tab: grouped by state with reasons and evidence.
    pub(super) fn notebook_decisions_tab(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        acts: &mut Vec<NbAction>,
    ) {
        let Some(data) = self.notebook_data(entry.id) else {
            return;
        };
        let row = self.shown_row(&data, ArtifactKind::Decisions).cloned();
        ui.label(section(format!("{}  Decisiones", icons::GAVEL)));
        ui.add_space(SPACE_8);
        let Some(row) = row else {
            components::card_frame(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.create_prompt(
                    ui,
                    &data,
                    ArtifactKind::Decisions,
                    "Todavía no hay decisiones. La IA local distingue lo que se acordó de lo \
                     que solo se propuso, con la frase exacta.",
                    "Buscar decisiones",
                    acts,
                );
            });
            self.put_back(data);
            return;
        };
        self.kind_job_state(ui, &data, ArtifactKind::Decisions, acts);
        self.artifact_meta(ui, &data, &row, acts);
        let decisions: Decisions = if row.valid {
            serde_json::from_value(row.json.clone()).unwrap_or_default()
        } else {
            Decisions::default()
        };
        if row.valid && decisions.decisions.is_empty() {
            ui.add_space(SPACE_8);
            ui.label(body_secondary(
                ui,
                "No se tomaron decisiones en esta reunión.",
            ));
        }
        for state in DecisionState::ALL {
            let items: Vec<_> = decisions
                .decisions
                .iter()
                .filter(|d| d.state == state)
                .collect();
            if items.is_empty() {
                continue;
            }
            ui.add_space(SPACE_12);
            ui.label(meta(ui, format!("{} ({})", state.label(), items.len())));
            for d in items {
                ui.add_space(SPACE_4);
                components::card_frame(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    evidence_row(ui, &d.text, &d.segment_ids, &d.quote, &data, acts);
                    for reason in &d.reasons {
                        ui.label(meta(ui, format!("Motivo: {reason}")));
                    }
                    if let Some(old) = &d.replaces {
                        ui.label(meta(ui, format!("Sustituye a: {old}")));
                    }
                    if !d.quote.trim().is_empty() {
                        ui.add(
                            egui::Label::new(meta(ui, format!("«{}»", d.quote.trim()))).wrap(true),
                        );
                    }
                });
            }
        }
        self.put_back(data);
    }

    /// Names of the voices of a recording ("Micrófono" → "Yo", "Sistema" → names).
    pub(super) fn voices_card(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        keys: &[(String, usize)],
    ) {
        let names = self.voice_names(entry.id);
        let mut save = false;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::USERS,
                "Voces de esta grabación",
                "Los nombres solo cambian cómo se muestran las voces aquí y al exportar. \
                 Scrivano no reconoce a nadie por su voz.",
            );
            if keys.is_empty() {
                ui.label(body_secondary(ui, "Esta grabación no distingue voces."));
                return;
            }
            for (key, count) in keys {
                let buffer = self
                    .nb
                    .voice_buffers
                    .entry(key.clone())
                    .or_insert_with(|| names.alias(key).unwrap_or_default().to_string());
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [MENU_WIDTH, MIN_TARGET],
                        egui::Label::new(body(format!("{key} ({count})"))),
                    );
                    let hint = if key == voices::MIC {
                        "Por ejemplo: Yo"
                    } else {
                        "Por ejemplo: Laura"
                    };
                    let field = ui.add(
                        egui::TextEdit::singleline(buffer)
                            .margin(egui::vec2(SPACE_8, SPACE_8))
                            .hint_text(hint)
                            .char_limit(40)
                            .desired_width(FIELD_MAX_WIDTH.min(ui.available_width())),
                    );
                    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                });
            }
            ui.add_space(SPACE_8);
            ui.horizontal(|ui| {
                if components::primary_button(ui, Some(icons::CHECK), "Guardar nombres").clicked() {
                    save = true;
                }
                if components::ghost_button(ui, None, "Cerrar").clicked() {
                    self.nb.voices_open = false;
                    self.nb.voice_buffers.clear();
                }
            });
        });
        if save {
            let mut failed = false;
            if let Some(db) = &self.db {
                for (key, name) in &self.nb.voice_buffers {
                    if voices::rename(db.conn(), entry.id, key, Some(name)).is_err() {
                        failed = true;
                    }
                }
            }
            if failed {
                self.show_error("No se pudieron guardar los nombres de las voces.");
            } else {
                self.show_info(
                    "Nombres guardados. Los resultados de la IA se marcan como desactualizados.",
                );
            }
            self.nb.voices_open = false;
            self.nb.voice_buffers.clear();
            self.nb.voices_cache = None;
            self.nb.dirty = true;
            if let Err(e) = self
                .db
                .as_ref()
                .map(|db| worker::write_transcript_mirror(db, entry.id))
                .unwrap_or(Ok(()))
            {
                eprintln!("[notebook] no se pudo actualizar el archivo de texto: {e}");
            }
        }
    }

    /// Remote provider consent: shows the provider, the model and the exact text.
    pub(super) fn consent_dialog(&mut self, ctx: &egui::Context) {
        if self.nb.consent.is_none() {
            self.nb.consent = self.consent_gate.take_pending();
        }
        let Some(pending) = &self.nb.consent else {
            return;
        };
        let mut answer = None;
        egui::Window::new("¿Enviar este texto fuera de tu equipo?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(DIALOG_WIDTH)
            .show(ctx, |ui| {
                ui.set_max_width(DIALOG_WIDTH);
                components::callout(
                    ui,
                    NoticeKind::Warning,
                    "Activaste un proveedor remoto. Este texto saldrá de tu equipo; nada se \
                     envía sin tu permiso y no se reenvía solo.",
                );
                ui.add_space(SPACE_8);
                ui.label(body(format!("Proveedor: {}", pending.preview.provider)));
                ui.label(body(format!("Modelo: {}", pending.preview.model)));
                ui.add_space(SPACE_8);
                ui.label(meta(ui, "Texto exacto que se enviará"));
                egui::ScrollArea::vertical()
                    .max_height(PROMPT_EDITOR_HEIGHT * 3.0)
                    .show(ui, |ui| {
                        let mut text = pending.preview.text.as_str();
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .desired_width(f32::INFINITY)
                                .font(editor_font()),
                        );
                    });
                ui.add_space(SPACE_12);
                ui.horizontal(|ui| {
                    if components::primary_button(
                        ui,
                        Some(icons::PAPER_PLANE_RIGHT),
                        "Enviar esta vez",
                    )
                    .clicked()
                    {
                        answer = Some(true);
                    }
                    if components::secondary_button(ui, None, "No enviar").clicked() {
                        answer = Some(false);
                    }
                });
            });
        if let Some(approved) = answer {
            if let Some(pending) = self.nb.consent.take() {
                pending.answer(approved);
            }
        }
    }
}

/// Plain text of an executive summary (for "Copiar").
fn executive_text(exec: &Executive) -> String {
    let mut out = String::new();
    if let Some(o) = &exec.objective {
        out.push_str(&format!("Objetivo: {o}\n"));
    }
    for (heading, list) in [
        ("Puntos principales", &exec.points),
        ("Acuerdos", &exec.agreements),
        ("Riesgos", &exec.risks),
    ] {
        if !list.is_empty() {
            out.push_str(&format!("\n{heading}\n"));
            for p in list {
                out.push_str(&format!("- {}\n", p.text));
            }
        }
    }
    if let Some(next) = &exec.next_step {
        out.push_str(&format!("\nPróximo paso: {}\n", next.text));
    }
    out
}

/// Runs a question off the UI thread: retrieval in SQLite, then the model.
fn run_ask(
    db_path: &std::path::Path,
    backend: Option<
        Result<
            std::sync::Arc<dyn crate::notebook::llm::TextGenerator>,
            crate::notebook::llm::LlmError,
        >,
    >,
    model: &str,
    question: &str,
    scope: &Scope,
) -> Result<AskResult, String> {
    let db = Database::open(&db_path.to_path_buf())
        .map_err(|_| "No se pudo abrir la biblioteca.".to_string())?;
    let context = search::retrieve_context(
        db.conn(),
        question,
        scope,
        ask::MAX_HITS,
        ask::CONTEXT_CHARS,
    )
    .map_err(|_| "No se pudo buscar en las reuniones.".to_string())?;
    if context.is_empty() {
        return Ok(AskResult::not_found());
    }
    let backend = backend
        .ok_or_else(|| "La IA local no está lista.".to_string())?
        .map_err(|e| e.to_string())?;
    let mut titles = HashMap::new();
    let mut names: HashMap<i64, VoiceNames> = HashMap::new();
    for c in &context {
        let rid = c.segment.recording_id;
        if let std::collections::hash_map::Entry::Vacant(slot) = titles.entry(rid) {
            if let Ok(Some(entry)) = db.get_recording(rid) {
                slot.insert(display_title(&entry).to_string());
            }
            names.insert(rid, voices::load(db.conn(), rid).unwrap_or_default());
        }
    }
    let speaker = |c: &search::ContextSegment| {
        names
            .get(&c.segment.recording_id)
            .and_then(|n| n.of_segment(&c.segment))
            .map(str::to_string)
    };
    ask::ask(
        backend.as_ref(),
        model,
        question,
        &context,
        &titles,
        &speaker,
    )
    .map_err(|e| e.to_string())
}
