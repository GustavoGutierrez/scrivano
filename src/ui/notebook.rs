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
use crate::notebook::ask::{self, AskResult};
use crate::notebook::embedded::EmbeddedConfig;
use crate::notebook::followup::{self, Agenda};
use crate::notebook::jobs::{self, JobEvent, JobRow, JobStatus, Stage};
use crate::notebook::model::{
    ArtifactKind, Complete, DecisionItem, DecisionState, Decisions, EvidencePoint, Executive, Jira,
    TaskStatus,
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
    /// Text was put on the clipboard; shows this confirmation.
    Copied(&'static str),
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

/// Display name of a stored voice key: the built-in keys in the interface language,
/// anything else as stored. (The keys themselves are data and stay in Spanish.)
fn voice_key_label(key: &str) -> &str {
    voices::display_voice_name(key)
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
        tr!(es: "Escuchar este momento", en: "Listen to this moment").to_string()
    } else {
        let quote = quote.trim();
        trf!(es: "Escuchar este momento: «{quote}»", en: "Listen to this moment: \"{quote}\"")
    }
}

/// Puts `text` on the clipboard and queues the "copied" confirmation.
fn copy_to_clipboard(
    ui: &mut egui::Ui,
    text: String,
    message: &'static str,
    acts: &mut Vec<NbAction>,
) {
    ui.output_mut(|o| o.copied_text = text);
    acts.push(NbAction::Copied(message));
}

/// "Copiar" ghost button that copies `text()` when clicked.
fn copy_button(
    ui: &mut egui::Ui,
    label: &str,
    message: &'static str,
    text: impl FnOnce() -> String,
    acts: &mut Vec<NbAction>,
) {
    if components::ghost_button(ui, Some(icons::COPY), label).clicked() {
        copy_to_clipboard(ui, text(), message, acts);
    }
}

/// Copy button of a card header: copies `text()` and returns `true` when clicked (the
/// caller queues the confirmation, since the card body holds the action list).
fn header_copy_button(ui: &mut egui::Ui, label: &str, text: impl FnOnce() -> String) -> bool {
    let clicked = components::ghost_button(ui, Some(icons::COPY), label).clicked();
    if clicked {
        let text = text();
        ui.output_mut(|o| o.copied_text = text);
    }
    clicked
}

/// One line of a result with its evidence link on the right and, when `copy` is
/// given, an icon button that copies that text (with its confirmation message).
fn evidence_row(
    ui: &mut egui::Ui,
    text: &str,
    ids: &[i64],
    quote: &str,
    copy: Option<(String, &str, &'static str)>,
    data: &NotebookData,
    acts: &mut Vec<NbAction>,
) {
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        let has_copy = copy.is_some();
        if let Some((copy_text, tooltip, message)) = copy {
            if components::ghost_icon_button(ui, icons::COPY, tooltip).clicked() {
                copy_to_clipboard(ui, copy_text, message, acts);
            }
        }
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
            if anchor.is_some() || has_copy {
                // First line centred on the "▷ mm:ss" link or copy button beside it.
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
        evidence_row(ui, &p.text, &p.segment_ids, &p.quote, None, data, acts);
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
            AiProvider::RemoteOpenAi => {
                let model = self.settings.remote_model.trim();
                (!model.is_empty()).then(|| model.to_string())
            }
            AiProvider::OpenRouter => {
                let model = self.settings.openrouter_model.trim();
                (!model.is_empty()).then(|| model.to_string())
            }
            AiProvider::ChatGpt => {
                let model = self.settings.chatgpt_model.trim();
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
            AiProvider::RemoteOpenAi | AiProvider::OpenRouter => {
                let remote = crate::notebook::remote::config_for(&self.settings, &self.credentials);
                self.ai_model().is_some()
                    && crate::notebook::remote::parse_base_url(&remote.base_url).is_ok_and(|b| {
                        crate::notebook::remote::host_approved(&b, &remote.approved_hosts)
                    })
                    && (self.settings.ai_provider() != AiProvider::OpenRouter
                        || !remote.api_key.is_empty())
            }
            AiProvider::ChatGpt => {
                self.ai_model().is_some()
                    && crate::notebook::chatgpt::usable_session(&self.credentials).is_ok()
            }
        }
    }

    /// Why the chosen AI cannot be asked (plain Spanish).
    pub(super) fn ai_missing_reason(&self) -> &'static str {
        match self.settings.ai_provider() {
            AiProvider::Embedded => tr!(
                es: "Para crear resúmenes, tareas y decisiones descarga un modelo de la IA \
                 integrada en Ajustes → IA. Solo hace falta una vez.",
                en: "To create summaries, tasks and decisions, download an integrated AI model \
                 in Settings > AI. You only need to do this once."
            ),
            AiProvider::Ollama => tr!(
                es: "Para crear resúmenes, tareas y decisiones necesitas la IA local (Ollama) \
                 instalada y en marcha.",
                en: "To create summaries, tasks and decisions, local AI (Ollama) must be \
                 installed and running."
            ),
            AiProvider::OpenAiCompatible => tr!(
                es: "Para crear resúmenes, tareas y decisiones elige el modelo del servidor local \
                 en Ajustes → IA.",
                en: "To create summaries, tasks and decisions, choose the local server's model \
                 in Settings > AI."
            ),
            AiProvider::RemoteOpenAi => tr!(
                es: "Para crear resúmenes, tareas y decisiones configura el servidor remoto en \
                 Ajustes → IA: dirección, confirmación de envío y modelo.",
                en: "To create summaries, tasks and decisions, set up the remote server in \
                 Settings > AI: address, sending confirmation and model."
            ),
            AiProvider::OpenRouter => tr!(
                es: "Para crear resúmenes, tareas y decisiones inicia sesión en OpenRouter (o \
                 pon tu clave), confirma el envío y elige un modelo en Ajustes → IA.",
                en: "To create summaries, tasks and decisions, sign in to OpenRouter (or enter \
                 your key), confirm sending and choose a model in Settings > AI."
            ),
            AiProvider::ChatGpt => tr!(
                es: "Para crear resúmenes, tareas y decisiones continúa con ChatGPT y elige un \
                 modelo en Ajustes → IA.",
                en: "To create summaries, tasks and decisions, continue with ChatGPT and choose \
                 a model in Settings > AI."
            ),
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
                api_key: self
                    .credentials
                    .cached(&self.settings.openai_key_ref)
                    .filter(|_| !self.settings.openai_key_ref.is_empty())
                    .map(|k| k.expose().to_string())
                    .unwrap_or_default(),
                allow_remote: false,
            },
            remote: crate::notebook::remote::config_for(&self.settings, &self.credentials),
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
            Ok(Requested::UpToDate) => self.show_info(tr!(
                es: "Ya está al día: el texto y el modelo no han cambiado desde la última versión.",
                en: "Already up to date: the text and model haven't changed since the last version."
            )),
            Ok(_) => {}
            Err(e) => {
                eprintln!("[notebook] no se pudo encolar: {e}");
                self.show_error(tr!(
                    es: "No se pudo preparar la petición. Inténtalo de nuevo.",
                    en: "Couldn't prepare the request. Please try again."
                ));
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
            self.show_error(tr!(
                es: "No se pudo preparar la transcripción. Inténtalo de nuevo.",
                en: "Couldn't prepare the transcription. Please try again."
            ));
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
            NbAction::Copied(message) => self.show_info(message),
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
                        self.show_error(tr!(
                            es: "No se pudo guardar el cambio de la tarea.",
                            en: "Couldn't save the task change."
                        ));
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
                        self.show_error(tr!(
                            es: "No se pudo guardar la tarea.",
                            en: "Couldn't save the task."
                        ));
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
                            self.show_error(tr!(
                                es: "No se pudo preparar el seguimiento.",
                                en: "Couldn't prepare the follow-up."
                            ));
                        }
                    }
                }
            }
            NbAction::CloseFollowup => self.nb.followup = None,
            NbAction::SaveFollowup => {
                if let Some(agenda) = &self.nb.followup {
                    let text = followup::to_markdown(agenda);
                    self.save_export(entry, "seguimiento", "md", &text); // i18n-ignore: file name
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
            self.show_info(tr!(
                es: "Esta grabación todavía no tiene tareas que exportar.",
                en: "This recording has no tasks to export yet."
            ));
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
        self.save_export(entry, "tareas", ext, &text); // i18n-ignore: file name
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
            self.show_info(tr!(
                es: "Primero crea los borradores para Jira.",
                en: "Create the Jira drafts first."
            ));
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
            self.show_error(tr!(
                es: "Para preguntar activa la IA local y elige un modelo en Ajustes → IA local.",
                en: "To ask, turn on local AI and choose a model in Settings > Local AI."
            ));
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
        let transcription_language = self.settings.language_default.clone();
        let (tx, rx) = mpsc::channel();
        self.nb.ask_pending = Some((entry.id, rx));
        self.nb.ask_result = None;
        let ctx = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("notebook-ask".into())
            .spawn(move || {
                let result = run_ask(
                    &db_path,
                    backend,
                    &model,
                    &question,
                    &scope,
                    &transcription_language,
                );
                let _ = tx.send(result);
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        if spawned.is_err() {
            self.nb.ask_pending = None;
            self.show_error(tr!(
                es: "No se pudo preparar la pregunta.",
                en: "Couldn't prepare the question."
            ));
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
                components::control_row(ui, |ui| {
                    if components::ghost_button(
                        ui,
                        Some(icons::X),
                        tr!(es: "Cancelar", en: "Cancel"),
                    )
                    .clicked()
                    {
                        acts.push(NbAction::CancelJob(activity.job_id));
                    }
                    let more = if queued > 0 {
                        trf!(es: " Después: {queued} en cola.", en: " Then: {queued} queued.")
                    } else {
                        String::new()
                    };
                    ui.label(meta(
                        ui,
                        trf!(
                            es: "Puedes seguir usando Scrivano mientras tanto.{more}",
                            en: "You can keep using Scrivano meanwhile.{more}"
                        ),
                    ));
                });
            });
        } else if let Some(job) = transcribe
            .as_ref()
            .filter(|j| matches!(j.status, JobStatus::Failed | JobStatus::Cancelled))
        {
            show(ui, &mut |ui| {
                let text = match (&job.status, &job.error) {
                    (JobStatus::Cancelled, _) => tr!(
                        es: "Cancelaste la transcripción. El audio está guardado.",
                        en: "You cancelled the transcription. The audio is saved."
                    )
                    .to_string(),
                    (_, Some(error)) => trf!(
                        es: "El audio está guardado, pero no se pudo crear el texto. {error}",
                        en: "The audio is saved, but the text couldn't be created. {error}"
                    ),
                    _ => tr!(
                        es: "El audio está guardado, pero no se pudo crear el texto.",
                        en: "The audio is saved, but the text couldn't be created."
                    )
                    .to_string(),
                };
                components::callout(ui, NoticeKind::Error, &text);
                ui.add_space(SPACE_8);
                if components::secondary_button(
                    ui,
                    Some(icons::ARROW_CLOCKWISE),
                    tr!(es: "Reintentar", en: "Retry"),
                )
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
                    &trn!(
                        queued,
                        es: [
                            "En cola: {queued} trabajo para esta grabación. Se harán en orden, \
                             sin interrumpir otras grabaciones.",
                            "En cola: {queued} trabajos para esta grabación. Se harán en orden, \
                             sin interrumpir otras grabaciones."
                        ],
                        en: [
                            "Queued: {queued} job for this recording. They run in order, without \
                             interrupting other recordings.",
                            "Queued: {queued} jobs for this recording. They run in order, without \
                             interrupting other recordings."
                        ]
                    ),
                    IconTextStyle::body(p.text_secondary),
                );
            });
        } else if !data.has_text && transcribe.is_none() {
            show(ui, &mut |ui| {
                components::callout(
                    ui,
                    NoticeKind::Info,
                    tr!(
                        es: "Esta grabación todavía no tiene texto. Puedes crearlo ahora; el \
                     audio no se modifica.",
                        en: "This recording has no text yet. You can create it now; the audio \
                     isn't changed."
                    ),
                );
                ui.add_space(SPACE_8);
                if components::primary_button(
                    ui,
                    Some(icons::TEXT_AA),
                    tr!(es: "Transcribir ahora", en: "Transcribe now"),
                )
                .clicked()
                {
                    acts.push(NbAction::Transcribe);
                }
            });
        } else if let Some(job) = correct.filter(|j| j.status == JobStatus::Failed) {
            show(ui, &mut |ui| {
                components::callout(ui, NoticeKind::Warning, &{
                    let error = job.error.as_deref().unwrap_or_default();
                    trf!(
                        es: "No se pudo corregir el texto con la IA local; se muestra el de la \
                     transcripción. {error}",
                        en: "Local AI couldn't correct the text; the transcript is shown as \
                     is. {error}"
                    )
                });
                ui.add_space(SPACE_8);
                if components::secondary_button(
                    ui,
                    Some(icons::ARROW_CLOCKWISE),
                    tr!(es: "Reintentar", en: "Retry"),
                )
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
                components::control_row(ui, |ui| {
                    ui.spinner();
                    let label = kind.label();
                    let text = if pct >= 0 {
                        trf!(
                            es: "Creando «{label}» con la IA local… {pct} %",
                            en: "Creating \"{label}\" with local AI… {pct}%"
                        )
                    } else {
                        trf!(
                            es: "Creando «{label}» con la IA local…",
                            en: "Creating \"{label}\" with local AI…"
                        )
                    };
                    ui.label(body_secondary(ui, text));
                    if components::ghost_button(
                        ui,
                        Some(icons::X),
                        tr!(es: "Cancelar", en: "Cancel"),
                    )
                    .clicked()
                    {
                        acts.push(NbAction::CancelJob(job.id));
                    }
                });
                true
            }
            JobStatus::Queued => {
                components::control_row(ui, |ui| {
                    components::icon_text(
                        ui,
                        icons::HOURGLASS,
                        &{
                            let label = kind.label();
                            trf!(es: "«{label}» está en cola.", en: "\"{label}\" is queued.")
                        },
                        IconTextStyle::body(palette(ui).text_secondary),
                    );
                    if components::ghost_button(
                        ui,
                        Some(icons::X),
                        tr!(es: "Cancelar", en: "Cancel"),
                    )
                    .clicked()
                    {
                        acts.push(NbAction::CancelJob(job.id));
                    }
                });
                true
            }
            JobStatus::Failed => {
                let label = kind.label();
                let error = job.error.as_deref().unwrap_or_default();
                let message = trf!(
                    es: "No se pudo crear «{label}». {error}",
                    en: "Couldn't create \"{label}\". {error}"
                );
                components::callout(ui, NoticeKind::Error, &message);
                ui.add_space(SPACE_4);
                if components::secondary_button(
                    ui,
                    Some(icons::ARROW_CLOCKWISE),
                    tr!(es: "Reintentar", en: "Retry"),
                )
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
        components::control_row(ui, |ui| {
            if row.stale {
                components::status_badge(ui, tr!(es: "Desactualizado", en: "Outdated"), p.warning);
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Secondary,
                            tr!(es: "Regenerar", en: "Regenerate"),
                        )
                        .icon(icons::ARROWS_CLOCKWISE)
                        .tooltip(tr!(
                            es: "La transcripción cambió después de crear este resultado",
                            en: "The transcript changed after this result was created"
                        )),
                    )
                    .clicked()
                {
                    acts.push(NbAction::Request(kind));
                }
            }
            let older = self.nb.shown_version.contains_key(&kind);
            let date = crate::library_index::long_date_label(&row.created_at);
            ui.label(meta(
                ui,
                trf!(
                    es: "Versión {} · {} · {}",
                    en: "Version {} · {} · {}",
                    row.revision,
                    date,
                    row.model
                ),
            ));
            if count > 1
                && components::ghost_button(
                    ui,
                    Some(icons::CLOCK_COUNTER_CLOCKWISE),
                    tr!(es: "Ver versiones", en: "Versions"),
                )
                .clicked()
            {
                acts.push(NbAction::ToggleVersions(kind));
            }
            if older
                && components::ghost_button(
                    ui,
                    Some(icons::ARROW_U_UP_LEFT),
                    tr!(es: "Ver la última", en: "Show latest"),
                )
                .clicked()
            {
                acts.push(NbAction::ShowVersion(kind, None));
            }
        });
        if self.nb.versions_open == Some(kind) {
            if let Some(versions) = data.versions.get(&kind) {
                ui.add_space(SPACE_4);
                for v in versions {
                    components::control_row(ui, |ui| {
                        let mut notes = Vec::new();
                        if v.stale {
                            notes.push(tr!(es: "desactualizada", en: "outdated"));
                        }
                        if !v.valid {
                            notes.push(tr!(es: "borrador no válido", en: "invalid draft"));
                        }
                        let notes = if notes.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", notes.join(", "))
                        };
                        let date = crate::library_index::long_date_label(&v.created_at);
                        ui.label(meta(
                            ui,
                            trf!(
                                es: "Versión {} · {} · {}{}",
                                en: "Version {} · {} · {}{}",
                                v.revision,
                                date,
                                v.model,
                                notes
                            ),
                        ));
                        let current = self
                            .nb
                            .shown_version
                            .get(&kind)
                            .copied()
                            .unwrap_or(data.latest.get(&kind).map_or(-1, |l| l.id))
                            == v.id;
                        if !current
                            && components::ghost_button(
                                ui,
                                Some(icons::EYE),
                                tr!(es: "Ver", en: "View"),
                            )
                            .clicked()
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
                tr!(
                    es: "Borrador no válido: la respuesta de la IA local no se pudo comprobar \
                 con la transcripción, así que no se usa como resultado.",
                    en: "Invalid draft: the local AI's answer couldn't be checked against the \
                 transcript, so it isn't used as a result."
                ),
            );
            for issue in row.issues.iter().take(5) {
                ui.label(meta(ui, issue));
            }
            if components::secondary_button(
                ui,
                Some(icons::ARROW_CLOCKWISE),
                tr!(es: "Reintentar", en: "Retry"),
            )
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
                    trf!(
                        es: "Ajustes de la comprobación ({})",
                        en: "Check adjustments ({})",
                        row.warnings.len()
                    ),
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
            ui.label(meta(
                ui,
                tr!(
                    es: "Hace falta el texto de la grabación.",
                    en: "The recording's text is needed."
                ),
            ));
            return;
        }
        if self.ai_model().is_none() {
            ui.label(meta(
                ui,
                tr!(
                    es: "Activa la IA local (Ollama) y elige un modelo en Ajustes → IA local.",
                    en: "Turn on local AI (Ollama) and choose a model in Settings > Local AI."
                ),
            ));
            if components::secondary_button(
                ui,
                Some(icons::GEAR),
                tr!(es: "Ver ajustes de IA", en: "AI settings"),
            )
            .clicked()
            {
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
            components::card_title(
                ui,
                icons::SPARKLE,
                tr!(
                    es: "Notas de una versión anterior",
                    en: "Notes from an earlier version"
                ),
            );
            ui.label(body_secondary(
                ui,
                tr!(
                    es: "Este resumen se hizo con una versión anterior de Scrivano y no enlaza \
                 cada idea con su momento del audio. Puedes generar las notas nuevas: resumen, \
                 tareas y decisiones con enlaces.",
                    en: "This summary was made with an earlier version of Scrivano and doesn't \
                 link each idea to its moment in the audio. You can create the new notes: \
                 summary, tasks and decisions with links."
                ),
            ));
            ui.add_space(SPACE_8);
            let tooltip = if !has_text {
                tr!(es: "Hace falta el texto de la grabación", en: "The recording's text is needed")
            } else if !ai {
                tr!(
                    es: "Activa la IA local y elige un modelo en Ajustes → IA",
                    en: "Turn on local AI and choose a model in Settings > AI"
                )
            } else {
                tr!(
                    es: "Crear resumen, tareas y decisiones con la IA local",
                    en: "Create the summary, tasks and decisions with local AI"
                )
            };
            if ui
                .add(
                    ActionButton::new(
                        ButtonKind::Secondary,
                        tr!(es: "Generar notas", en: "Create notes"),
                    )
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
                (
                    SummaryVariant::Executive,
                    tr!(es: "Ejecutivo", en: "Executive"),
                ),
                (SummaryVariant::Complete, tr!(es: "Completo", en: "Full")),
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
                components::card_title(
                    ui,
                    icons::FILE_TEXT,
                    tr!(es: "Resumen ejecutivo", en: "Executive summary"),
                );
                self.create_prompt(
                    ui,
                    data,
                    kind,
                    tr!(
                        es: "La IA local puede leer la transcripción y escribir un resumen breve \
                     con enlaces a cada momento. Todo se hace en tu equipo.",
                        en: "Local AI can read the transcript and write a short summary with links \
                     to each moment. Everything happens on your computer."
                    ),
                    tr!(es: "Crear resumen", en: "Create summary"),
                    acts,
                );
                return;
            };
            let parsed = row
                .valid
                .then(|| serde_json::from_value::<Executive>(row.json.clone()).ok())
                .flatten();
            let mut copied = false;
            components::collapsible_with_actions(
                ui,
                ("nb_executive", data.recording_id),
                section(trf!(
                    es: "{}  Resumen ejecutivo",
                    en: "{}  Executive summary",
                    icons::FILE_TEXT
                )),
                true,
                |ui| {
                    if let Some(exec) = &parsed {
                        copied = header_copy_button(ui, tr!(es: "Copiar", en: "Copy"), || {
                            executive_text(exec)
                        });
                    }
                },
                |ui| {
                    self.kind_job_state(ui, data, kind, acts);
                    self.artifact_meta(ui, data, &row, acts);
                    let Some(exec) = &parsed else {
                        return;
                    };
                    if let Some(objective) = &exec.objective {
                        ui.add_space(SPACE_8);
                        ui.add(egui::Label::new(body(objective).strong()).wrap(true));
                    }
                    let points = tr!(es: "Puntos principales", en: "Key points");
                    points_block(ui, points, &exec.points, data, acts);
                    let agreements = tr!(es: "Acuerdos", en: "Agreements");
                    points_block(ui, agreements, &exec.agreements, data, acts);
                    points_block(ui, tr!(es: "Riesgos", en: "Risks"), &exec.risks, data, acts);
                    if let Some(next) = &exec.next_step {
                        let heading = tr!(es: "Próximo paso", en: "Next step");
                        points_block(ui, heading, std::slice::from_ref(next), data, acts);
                    }
                },
            );
            if copied {
                acts.push(NbAction::Copied(tr!(
                    es: "Se copió el resumen ejecutivo.",
                    en: "Executive summary copied."
                )));
            }
        });
    }

    fn complete_card(&mut self, ui: &mut egui::Ui, data: &NotebookData, acts: &mut Vec<NbAction>) {
        let kind = ArtifactKind::Complete;
        let row = self.shown_row(data, kind).cloned();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(row) = row else {
                components::card_title(
                    ui,
                    icons::ARTICLE,
                    tr!(es: "Resumen completo", en: "Full summary"),
                );
                self.create_prompt(
                    ui,
                    data,
                    kind,
                    tr!(
                        es: "Un resumen por temas, en orden, con lo que se habló, las \
                     alternativas, los acuerdos y las preguntas abiertas.",
                        en: "A summary by topic, in order, with what was discussed, the \
                     alternatives, the agreements and the open questions."
                    ),
                    tr!(es: "Crear resumen completo", en: "Create full summary"),
                    acts,
                );
                return;
            };
            let parsed = row
                .valid
                .then(|| serde_json::from_value::<Complete>(row.json.clone()).ok())
                .flatten();
            let mut copied = false;
            components::collapsible_with_actions(
                ui,
                ("nb_complete", data.recording_id),
                section(trf!(
                    es: "{}  Resumen completo",
                    en: "{}  Full summary",
                    icons::ARTICLE
                )),
                true,
                |ui| {
                    if let Some(complete) = &parsed {
                        copied = header_copy_button(ui, tr!(es: "Copiar", en: "Copy"), || {
                            complete_text(complete)
                        });
                    }
                },
                |ui| self.complete_body(ui, data, &row, parsed.as_ref(), acts),
            );
            if copied {
                acts.push(NbAction::Copied(tr!(
                    es: "Se copió el resumen completo.",
                    en: "Full summary copied."
                )));
            }
        });
    }

    fn complete_body(
        &mut self,
        ui: &mut egui::Ui,
        data: &NotebookData,
        row: &ArtifactRow,
        complete: Option<&Complete>,
        acts: &mut Vec<NbAction>,
    ) {
        let kind = ArtifactKind::Complete;
        self.kind_job_state(ui, data, kind, acts);
        self.artifact_meta(ui, data, row, acts);
        let Some(complete) = complete else {
            return;
        };
        for chapter in &complete.chapters {
            ui.add_space(SPACE_12);
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if let Some((segment, secs)) = data.time_of(&[chapter.start_segment_id], "") {
                    let tooltip = tr!(es: "Escuchar desde aquí", en: "Listen from here");
                    if time_link(ui, secs, tooltip).clicked() {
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
                (
                    tr!(es: "Alternativas", en: "Alternatives"),
                    &chapter.alternatives,
                ),
                (tr!(es: "Acuerdos", en: "Agreements"), &chapter.agreements),
                (
                    tr!(es: "Preguntas abiertas", en: "Open questions"),
                    &chapter.open_questions,
                ),
            ] {
                if !list.is_empty() {
                    ui.label(meta(ui, heading));
                    for item in list {
                        ui.add(
                            egui::Label::new(body_secondary(ui, format!("- {item}"))).wrap(true),
                        );
                    }
                }
            }
        }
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
                    task.owner
                        .as_deref()
                        .unwrap_or(tr!(es: "Sin responsable", en: "No owner")),
                    style.clone(),
                );
                components::icon_text_separator(ui, &style);
                match task_due_label(task) {
                    Some(due) => {
                        let tooltip = match (&task.due_text, task.due_date) {
                            (Some(text), Some(_)) => trf!(
                                es: "Se dijo «{text}». Ir al momento",
                                en: "Said as \"{text}\". Go to the moment"
                            ),
                            _ => tr!(
                                es: "Ir al momento en que se dijo",
                                en: "Go to the moment it was said"
                            )
                            .to_string(),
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
                            tr!(es: "Sin fecha", en: "No due date"),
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
            let open: Vec<&ActionRow> = data
                .actions
                .iter()
                .filter(|t| t.status != TaskStatus::Descartada)
                .collect();
            if open.is_empty() {
                components::card_title(
                    ui,
                    icons::CHECK_CIRCLE,
                    tr!(es: "Próximos pasos", en: "Next steps"),
                );
                if data.latest.contains_key(&ArtifactKind::Tasks) {
                    self.kind_job_state(ui, data, ArtifactKind::Tasks, acts);
                    ui.label(body_secondary(
                        ui,
                        tr!(
                            es: "No se encontraron tareas en esta reunión.",
                            en: "No tasks were found in this meeting."
                        ),
                    ));
                } else {
                    self.create_prompt(
                        ui,
                        data,
                        ArtifactKind::Tasks,
                        tr!(
                            es: "La IA local puede buscar las tareas, quién se encarga y para \
                                 cuándo.",
                            en: "Local AI can find the tasks, who owns them and when they're due."
                        ),
                        tr!(es: "Buscar tareas", en: "Find tasks"),
                        acts,
                    );
                }
                return;
            }
            let count = open.len();
            let mut copied = false;
            components::collapsible_with_actions(
                ui,
                ("nb_next_steps", data.recording_id),
                section(trf!(
                    es: "{}  Próximos pasos ({count})",
                    en: "{}  Next steps ({count})",
                    icons::CHECK_CIRCLE
                )),
                true,
                |ui| {
                    let label = tr!(es: "Copiar tareas", en: "Copy tasks");
                    copied = header_copy_button(ui, label, || tasks_text(&open));
                },
                |ui| {
                    for task in &open {
                        ui.add_space(SPACE_4);
                        Self::next_step_row(ui, task, data, p.info, acts);
                    }
                    ui.add_space(SPACE_4);
                    let all = tr!(es: "Ver todas las tareas", en: "All tasks");
                    if components::ghost_button(ui, Some(icons::ARROW_RIGHT), all).clicked() {
                        self.detail_tab = DetailTab::Tasks;
                    }
                },
            );
            if copied {
                acts.push(NbAction::Copied(tr!(
                    es: "Se copiaron las tareas.",
                    en: "Tasks copied."
                )));
            }
        });
    }

    /// One task of "Próximos pasos": checkbox, title (first line centred on the
    /// checkbox), "Sugerida" badge and the owner / due date line.
    fn next_step_row(
        ui: &mut egui::Ui,
        task: &ActionRow,
        data: &NotebookData,
        badge_color: egui::Color32,
        acts: &mut Vec<NbAction>,
    ) {
        ui.horizontal_top(|ui| {
            let mut done = task.status == TaskStatus::Hecha;
            let tooltip = if done {
                tr!(es: "Marcar como pendiente", en: "Mark as pending")
            } else {
                tr!(es: "Marcar como hecha", en: "Mark as done")
            };
            // The checkbox is MIN_TARGET high with its box centred; the title is padded
            // so its first line sits on that centre.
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
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if task.status == TaskStatus::Sugerida {
                        ui.allocate_ui_with_layout(
                            egui::vec2(0.0, MIN_TARGET),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                let badge = tr!(es: "Sugerida", en: "Suggested");
                                components::status_badge(ui, badge, badge_color);
                            },
                        );
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        let color = ui.visuals().text_color();
                        let mut format = egui::TextFormat {
                            font_id: egui::FontId::proportional(FONT_BODY),
                            color,
                            ..Default::default()
                        };
                        if task.status == TaskStatus::Hecha {
                            format.strikethrough = egui::Stroke::new(BORDER_WIDTH, color);
                        }
                        let job = egui::text::LayoutJob::single_section(task.title.clone(), format);
                        components::label_beside_target(ui, job);
                    });
                });
                Self::task_meta_line(ui, task, data, acts);
            });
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
                components::card_title(ui, icons::GAVEL, tr!(es: "Decisiones", en: "Decisions"));
                self.create_prompt(
                    ui,
                    data,
                    ArtifactKind::Decisions,
                    tr!(
                        es: "La IA local puede reunir lo que se decidió y lo que solo se propuso.",
                        en: "Local AI can gather what was decided and what was only proposed."
                    ),
                    tr!(es: "Buscar decisiones", en: "Find decisions"),
                    acts,
                );
                return;
            };
            let count = decisions.decisions.len();
            let mut copied = false;
            components::collapsible_with_actions(
                ui,
                ("nb_decisions", data.recording_id),
                section(trf!(
                    es: "{}  Decisiones ({count})",
                    en: "{}  Decisions ({count})",
                    icons::GAVEL
                )),
                true,
                |ui| {
                    if count > 0 {
                        let label = tr!(es: "Copiar todas", en: "Copy all");
                        copied = header_copy_button(ui, label, || decisions_text(&decisions));
                    }
                },
                |ui| {
                    if count == 0 {
                        ui.label(body_secondary(
                            ui,
                            tr!(
                                es: "No se tomaron decisiones en esta reunión.",
                                en: "No decisions were made in this meeting."
                            ),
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
                            let copy = Some((
                                decision_text(d),
                                tr!(es: "Copiar decisión", en: "Copy decision"),
                                tr!(es: "Se copió la decisión.", en: "Decision copied."),
                            ));
                            evidence_row(ui, &d.text, &d.segment_ids, &d.quote, copy, data, acts);
                        }
                    }
                    ui.add_space(SPACE_4);
                    if components::ghost_button(
                        ui,
                        Some(icons::ARROW_RIGHT),
                        tr!(es: "Ver todas las decisiones", en: "All decisions"),
                    )
                    .clicked()
                    {
                        self.detail_tab = DetailTab::Decisions;
                    }
                },
            );
            if copied {
                acts.push(NbAction::Copied(tr!(
                    es: "Se copiaron las decisiones.",
                    en: "Decisions copied."
                )));
            }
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
                            .accessible(tr!(es: "Preguntar", en: "Ask"))
                            .tooltip(tr!(es: "Preguntar", en: "Ask"))
                            .enabled(can_send),
                    );
                    let category = entry.category.clone();
                    let scope_label = match self.nb.ask_scope {
                        AskScope::Recording => {
                            tr!(es: "Esta reunión", en: "This meeting").to_string()
                        }
                        AskScope::Project => {
                            let name = category
                                .as_deref()
                                .unwrap_or(tr!(es: "sin categoría", en: "no category"));
                            trf!(es: "Proyecto «{name}»", en: "Project \"{name}\"")
                        }
                        AskScope::Library => {
                            tr!(es: "Toda la biblioteca", en: "Whole library").to_string()
                        }
                    };
                    components::combo_box(ui, "nb_ask_scope", scope_label, MENU_WIDTH, |ui| {
                        if components::combo_option(
                            ui,
                            self.nb.ask_scope == AskScope::Recording,
                            tr!(es: "Esta reunión", en: "This meeting"),
                        )
                        .clicked()
                        {
                            self.nb.ask_scope = AskScope::Recording;
                        }
                        if let Some(category) = &category {
                            let category = crate::recording_filter::category_label(category);
                            if components::combo_option(
                                ui,
                                self.nb.ask_scope == AskScope::Project,
                                trf!(
                                    es: "Proyecto «{category}»",
                                    en: "Project \"{category}\""
                                ),
                            )
                            .clicked()
                            {
                                self.nb.ask_scope = AskScope::Project;
                            }
                        }
                        if components::combo_option(
                            ui,
                            self.nb.ask_scope == AskScope::Library,
                            tr!(es: "Toda la biblioteca", en: "Whole library"),
                        )
                        .clicked()
                        {
                            self.nb.ask_scope = AskScope::Library;
                        }
                    });
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.nb.ask_query)
                            .margin(egui::vec2(SPACE_8, SPACE_8))
                            .hint_text(tr!(es: "Pregunta a esta reunión…", en: "Ask this meeting…"))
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
                busy_label(
                    ui,
                    tr!(
                        es: "Buscando en las reuniones y preguntando a la IA local…",
                        en: "Searching the meetings and asking local AI…"
                    ),
                );
            }
            let Some((rid, result)) = self.nb.ask_result.clone() else {
                return;
            };
            if rid != entry.id {
                return;
            }
            ui.add_space(SPACE_12);
            if !result.found {
                components::callout(ui, NoticeKind::Info, ask::not_found_text());
                return;
            }
            ui.add(egui::Label::new(body(&result.answer)).wrap(true));
            ui.add_space(SPACE_8);
            ui.label(meta(ui, tr!(es: "Fuentes", en: "Sources")));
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
                                .tooltip(tr!(es: "Ir a este momento", en: "Go to this moment")),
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
            if components::secondary_button(
                ui,
                Some(icons::COPY),
                tr!(es: "Copiar respuesta", en: "Copy answer"),
            )
            .clicked()
            {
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
                components::card_title(
                    ui,
                    icons::CALENDAR_CHECK,
                    tr!(es: "Seguimiento del proyecto", en: "Project follow-up"),
                );
                let shown = crate::recording_filter::category_label(category);
                ui.label(body_secondary(
                    ui,
                    trf!(
                        es: "Reúne las tareas confirmadas que siguen pendientes, las decisiones \
                         que cambiaron y lo que quedó abierto en las reuniones de «{shown}».",
                        en: "Gathers the confirmed tasks still pending, the decisions that changed \
                         and what was left open in the \"{shown}\" meetings."
                    ),
                ));
                ui.add_space(SPACE_8);
                if components::secondary_button(
                    ui,
                    Some(icons::LIST_CHECKS),
                    tr!(es: "Preparar seguimiento", en: "Prepare follow-up"),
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
                &trf!(es: "Seguimiento · {}", en: "Follow-up · {}", agenda.project),
            );
            ui.label(meta(
                ui,
                trn!(
                    agenda.meetings,
                    es: [
                        "Borrador a partir de {} reunión. Nada se da por cerrado solo: revisa \
                     cada punto.",
                        "Borrador a partir de {} reuniones. Nada se da por cerrado solo: revisa \
                     cada punto."
                    ],
                    en: [
                        "Draft based on {} meeting. Nothing is closed automatically: review each \
                     item.",
                        "Draft based on {} meetings. Nothing is closed automatically: review each \
                     item."
                    ],
                    agenda.meetings
                ),
            ));
            if agenda.items.is_empty() {
                ui.add_space(SPACE_8);
                ui.label(body_secondary(
                    ui,
                    tr!(
                        es: "No hay nada pendiente en este proyecto.",
                        en: "Nothing is pending in this project."
                    ),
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
                        let created = &item.source.created_at;
                        let date = crate::library_index::parse_created_at(created).map_or_else(
                            || created.clone(),
                            |d| crate::i18n::format_date(crate::i18n::lang(), d.date()),
                        );
                        let label = format!("{} · {}", item.source.recording_title, date);
                        if ui
                            .add(
                                ActionButton::new(ButtonKind::Ghost, &label)
                                    .icon(icons::PLAY)
                                    .tooltip(tr!(
                                        es: "Ir al momento en esa reunión",
                                        en: "Go to the moment in that meeting"
                                    )),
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
                let copy = tr!(es: "Copiar agenda", en: "Copy agenda");
                if components::secondary_button(ui, Some(icons::COPY), copy).clicked() {
                    ui.output_mut(|o| o.copied_text = followup::to_markdown(&agenda));
                }
                if components::ghost_button(
                    ui,
                    Some(icons::DOWNLOAD_SIMPLE),
                    tr!(es: "Guardar como Markdown", en: "Save as Markdown"),
                )
                .clicked()
                {
                    acts.push(NbAction::SaveFollowup);
                }
                if components::ghost_button(ui, None, tr!(es: "Cerrar", en: "Close")).clicked() {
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
                    tr!(es: "Exportar", en: "Export"),
                    tr!(es: "Exportar las tareas", en: "Export the tasks"),
                    |ui| {
                        ui.label(meta(ui, tr!(es: "Tareas", en: "Tasks")));
                        for (format, label) in [
                            (
                                "csv",
                                tr!(es: "Hoja de cálculo (.csv)", en: "Spreadsheet (.csv)"),
                            ),
                            (
                                "json",
                                tr!(es: "Datos JSON (.json)", en: "JSON data (.json)"),
                            ),
                        ] {
                            if components::menu_item(ui, icons::FILE_TEXT, label).clicked() {
                                acts.push(NbAction::ExportTasks(format));
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        ui.label(meta(
                            ui,
                            tr!(
                                es: "Borradores para Jira (no se publica nada)",
                                en: "Jira drafts (nothing is published)"
                            ),
                        ));
                        for (format, label) in [
                            (
                                "csv",
                                tr!(es: "Importación de Jira (.csv)", en: "Jira import (.csv)"),
                            ),
                            (
                                "json",
                                tr!(es: "Datos JSON (.json)", en: "JSON data (.json)"),
                            ),
                        ] {
                            if components::menu_item(ui, icons::KANBAN, label).clicked() {
                                acts.push(NbAction::ExportJira(format));
                                ui.close_menu();
                            }
                        }
                    },
                );
                let open: Vec<&ActionRow> = data
                    .actions
                    .iter()
                    .filter(|t| t.status != TaskStatus::Descartada)
                    .collect();
                if !open.is_empty() {
                    copy_button(
                        ui,
                        tr!(es: "Copiar tareas", en: "Copy tasks"),
                        tr!(es: "Se copiaron las tareas.", en: "Tasks copied."),
                        || tasks_text(&open),
                        acts,
                    );
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(section(trf!(
                        es: "{}  Tareas",
                        en: "{}  Tasks",
                        icons::CHECK_CIRCLE
                    )));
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
                    tr!(
                        es: "Todavía no hay tareas. La IA local puede buscarlas en la \
                     conversación; tú decides cuáles se confirman.",
                        en: "No tasks yet. Local AI can find them in the conversation; you decide \
                     which ones to confirm."
                    ),
                    tr!(es: "Buscar tareas", en: "Find tasks"),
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
                TaskStatus::Sugerida => tr!(
                    es: "Sugeridas por la IA: revísalas y confirma",
                    en: "Suggested by AI: review and confirm them"
                ),
                TaskStatus::Aceptada => tr!(es: "Confirmadas", en: "Confirmed"),
                TaskStatus::Hecha => tr!(es: "Hechas", en: "Done"),
                TaskStatus::Descartada => tr!(es: "Descartadas", en: "Discarded"),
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
                components::field_label(ui, tr!(es: "Responsable", en: "Owner"));
                ui.add(
                    egui::TextEdit::singleline(&mut edit.owner)
                        .margin(egui::vec2(SPACE_8, SPACE_8))
                        .hint_text(tr!(es: "Nombre", en: "Name"))
                        .desired_width(FIELD_MAX_WIDTH.min(ui.available_width())),
                );
                components::field_label_help(
                    ui,
                    tr!(es: "Fecha", en: "Due date"),
                    tr!(
                        es: "Escribe la fecha como se dijo («el viernes») o como 24/10/2026. Se \
                     calcula a partir del día de la reunión.",
                        en: "Write the date as it was said (\"on Friday\") or as 24/10/2026. It's \
                     worked out from the day of the meeting."
                    ),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut edit.due)
                        .margin(egui::vec2(SPACE_8, SPACE_8))
                        .hint_text(tr!(es: "Por ejemplo: el viernes", en: "For example: on Friday"))
                        .desired_width(FIELD_MAX_WIDTH.min(ui.available_width())),
                );
                ui.add_space(SPACE_8);
                ui.horizontal(|ui| {
                    if components::primary_button(
                        ui,
                        Some(icons::CHECK),
                        tr!(es: "Guardar", en: "Save"),
                    )
                    .clicked()
                    {
                        acts.push(NbAction::SaveTaskEdit);
                    }
                    if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel"))
                        .clicked()
                    {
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
                    if components::primary_button(
                        ui,
                        Some(icons::CHECK),
                        tr!(es: "Confirmar", en: "Confirm"),
                    )
                    .clicked()
                    {
                        acts.push(status(TaskStatus::Aceptada));
                    }
                    if components::ghost_button(
                        ui,
                        Some(icons::X),
                        tr!(es: "Descartar", en: "Discard"),
                    )
                    .clicked()
                    {
                        acts.push(status(TaskStatus::Descartada));
                    }
                }
                TaskStatus::Aceptada => {
                    if components::secondary_button(
                        ui,
                        Some(icons::CHECK_CIRCLE),
                        tr!(es: "Marcar como hecha", en: "Mark as done"),
                    )
                    .clicked()
                    {
                        acts.push(status(TaskStatus::Hecha));
                    }
                    if components::ghost_button(
                        ui,
                        Some(icons::X),
                        tr!(es: "Descartar", en: "Discard"),
                    )
                    .clicked()
                    {
                        acts.push(status(TaskStatus::Descartada));
                    }
                }
                TaskStatus::Hecha => {
                    if components::ghost_button(
                        ui,
                        Some(icons::ARROW_U_UP_LEFT),
                        tr!(es: "Reabrir", en: "Reopen"),
                    )
                    .clicked()
                    {
                        acts.push(status(TaskStatus::Aceptada));
                    }
                }
                TaskStatus::Descartada => {
                    if components::ghost_button(
                        ui,
                        Some(icons::ARROW_U_UP_LEFT),
                        tr!(es: "Recuperar", en: "Restore"),
                    )
                    .clicked()
                    {
                        acts.push(status(TaskStatus::Sugerida));
                    }
                }
            }
            if components::ghost_button(
                ui,
                Some(icons::PENCIL_SIMPLE),
                tr!(es: "Editar", en: "Edit"),
            )
            .clicked()
            {
                acts.push(NbAction::StartTaskEdit(task.clone()));
            }
        });
    }

    fn jira_section(&mut self, ui: &mut egui::Ui, data: &NotebookData, acts: &mut Vec<NbAction>) {
        let row = self.shown_row(data, ArtifactKind::Jira).cloned();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(
                ui,
                icons::KANBAN,
                tr!(es: "Borradores para Jira", en: "Jira drafts"),
            );
            let Some(row) = row else {
                self.create_prompt(
                    ui,
                    data,
                    ArtifactKind::Jira,
                    tr!(
                        es: "Borradores de incidencias con criterios de aceptación. No se publica \
                     nada: los exportas y los importas tú.",
                        en: "Issue drafts with acceptance criteria. Nothing is published: you \
                     export and import them yourself."
                    ),
                    tr!(es: "Crear borradores para Jira", en: "Create Jira drafts"),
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
                            &format!("{} · {}", d.issue_type_label(), d.summary),
                            &d.segment_ids,
                            &d.quote,
                            None,
                            data,
                            acts,
                        );
                        for c in &d.acceptance_criteria {
                            let mark = if c.suggested {
                                tr!(es: " (sugerido por la IA)", en: " (suggested by AI)")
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
                tr!(es: "Columnas del CSV", en: "CSV columns"),
                tr!(
                    es: "Nombres de las columnas de resumen, tipo, descripción y etiquetas, \
                 separados por comas, como los espera tu importador de Jira.",
                    en: "Names of the summary, type, description and labels columns, separated \
                 by commas, as your Jira importer expects them."
                ),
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
        let decisions: Decisions = row
            .as_ref()
            .filter(|r| r.valid)
            .and_then(|r| serde_json::from_value(r.json.clone()).ok())
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !decisions.decisions.is_empty() {
                    copy_button(
                        ui,
                        tr!(es: "Copiar todas", en: "Copy all"),
                        tr!(es: "Se copiaron las decisiones.", en: "Decisions copied."),
                        || decisions_text(&decisions),
                        acts,
                    );
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(section(trf!(
                        es: "{}  Decisiones",
                        en: "{}  Decisions",
                        icons::GAVEL
                    )));
                });
            });
        });
        ui.add_space(SPACE_8);
        let Some(row) = row else {
            components::card_frame(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.create_prompt(
                    ui,
                    &data,
                    ArtifactKind::Decisions,
                    tr!(
                        es: "Todavía no hay decisiones. La IA local distingue lo que se acordó de \
                     lo que solo se propuso, con la frase exacta.",
                        en: "No decisions yet. Local AI tells what was agreed from what was only \
                     proposed, with the exact words."
                    ),
                    tr!(es: "Buscar decisiones", en: "Find decisions"),
                    acts,
                );
            });
            self.put_back(data);
            return;
        };
        self.kind_job_state(ui, &data, ArtifactKind::Decisions, acts);
        self.artifact_meta(ui, &data, &row, acts);
        if row.valid && decisions.decisions.is_empty() {
            ui.add_space(SPACE_8);
            ui.label(body_secondary(
                ui,
                tr!(
                    es: "No se tomaron decisiones en esta reunión.",
                    en: "No decisions were made in this meeting."
                ),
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
                    let copy = Some((
                        decision_text(d),
                        tr!(es: "Copiar decisión", en: "Copy decision"),
                        tr!(es: "Se copió la decisión.", en: "Decision copied."),
                    ));
                    evidence_row(ui, &d.text, &d.segment_ids, &d.quote, copy, &data, acts);
                    for reason in &d.reasons {
                        ui.label(meta(
                            ui,
                            trf!(es: "Motivo: {reason}", en: "Reason: {reason}"),
                        ));
                    }
                    if let Some(old) = &d.replaces {
                        ui.label(meta(
                            ui,
                            trf!(es: "Sustituye a: {old}", en: "Replaces: {old}"),
                        ));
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
                tr!(es: "Voces de esta grabación", en: "Voices in this recording"),
                tr!(
                    es: "Los nombres solo cambian cómo se muestran las voces aquí y al exportar. \
                 Scrivano no reconoce a nadie por su voz.",
                    en: "Names only change how voices are shown here and in exports. Scrivano \
                 doesn't recognize anyone by their voice."
                ),
            );
            if keys.is_empty() {
                ui.label(body_secondary(
                    ui,
                    tr!(
                        es: "Esta grabación no distingue voces.",
                        en: "This recording doesn't tell voices apart."
                    ),
                ));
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
                        egui::Label::new(body(format!("{} ({count})", voice_key_label(key)))),
                    );
                    let hint = if key == voices::MIC {
                        tr!(es: "Por ejemplo: Yo", en: "For example: Me")
                    } else {
                        tr!(es: "Por ejemplo: Laura", en: "For example: Laura")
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
                if components::primary_button(
                    ui,
                    Some(icons::CHECK),
                    tr!(es: "Guardar nombres", en: "Save names"),
                )
                .clicked()
                {
                    save = true;
                }
                if components::ghost_button(ui, None, tr!(es: "Cerrar", en: "Close")).clicked() {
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
                self.show_error(tr!(
                    es: "No se pudieron guardar los nombres de las voces.",
                    en: "Couldn't save the voice names."
                ));
            } else {
                self.show_info(tr!(
                    es: "Nombres guardados. Los resultados de la IA se marcan como \
                         desactualizados.",
                    en: "Names saved. AI results are marked as outdated."
                ));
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
        let mut always = false;
        egui::Window::new(tr!(
            es: "¿Enviar este texto fuera de tu equipo?",
            en: "Send this text off your computer?"
        ))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(DIALOG_WIDTH)
        .show(ctx, |ui| {
            ui.set_max_width(DIALOG_WIDTH);
            components::callout(
                ui,
                NoticeKind::Warning,
                tr!(
                    es: "Activaste un proveedor remoto. Este texto saldrá de tu equipo; nada se \
                 envía sin tu permiso y no se reenvía solo.",
                    en: "You turned on a remote provider. This text will leave your computer; \
                 nothing is sent without your permission or resent on its own."
                ),
            );
            ui.add_space(SPACE_8);
            let provider = &pending.preview.provider;
            let model = &pending.preview.model;
            ui.label(body(
                trf!(es: "Proveedor: {provider}", en: "Provider: {provider}"),
            ));
            ui.label(body(trf!(es: "Modelo: {model}", en: "Model: {model}")));
            ui.add_space(SPACE_8);
            ui.label(meta(
                ui,
                tr!(es: "Texto exacto que se enviará", en: "Exact text that will be sent"),
            ));
            egui::ScrollArea::vertical()
                .drag_to_scroll(false)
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
                    tr!(es: "Enviar esta vez", en: "Send this time"),
                )
                .clicked()
                {
                    answer = Some(true);
                }
                if components::secondary_button(
                    ui,
                    Some(icons::CHECK_CIRCLE),
                    tr!(es: "Enviar siempre a este proveedor", en: "Always send to this provider"),
                )
                .on_hover_text(tr!(
                    es: "No volverá a preguntar para este proveedor. Puedes revocarlo en \
                         Ajustes → IA.",
                    en: "It won't ask again for this provider. You can revoke it in \
                         Settings → AI."
                ))
                .clicked()
                {
                    always = true;
                    answer = Some(true);
                }
                if components::secondary_button(ui, None, tr!(es: "No enviar", en: "Don't send"))
                    .clicked()
                {
                    answer = Some(false);
                }
            });
        });
        if let Some(approved) = answer {
            if let Some(pending) = self.nb.consent.take() {
                if always {
                    let provider = pending.preview.provider.clone();
                    self.persist_now(|s| {
                        if !s.remote_send_without_asking.contains(&provider) {
                            s.remote_send_without_asking.push(provider.clone());
                        }
                    });
                    self.consent_gate
                        .set_always(self.settings.remote_send_without_asking.clone());
                }
                pending.answer(approved);
            }
        }
    }
}

/// Plain text of an executive summary (for "Copiar").
fn executive_text(exec: &Executive) -> String {
    let mut out = String::new();
    if let Some(o) = &exec.objective {
        out.push_str(&trf!(es: "Objetivo: {o}\n", en: "Goal: {o}\n"));
    }
    for (heading, list) in [
        (
            tr!(es: "Puntos principales", en: "Key points"),
            &exec.points,
        ),
        (tr!(es: "Acuerdos", en: "Agreements"), &exec.agreements),
        (tr!(es: "Riesgos", en: "Risks"), &exec.risks),
    ] {
        if !list.is_empty() {
            out.push_str(&format!("\n{heading}\n"));
            for p in list {
                out.push_str(&format!("- {}\n", p.text));
            }
        }
    }
    if let Some(next) = &exec.next_step {
        let next = &next.text;
        out.push_str(&trf!(es: "\nPróximo paso: {next}\n", en: "\nNext step: {next}\n"));
    }
    out
}

/// Markdown checklist of the tasks (for "Copiar tareas"); discarded tasks are left out.
fn tasks_text(tasks: &[&ActionRow]) -> String {
    let mut out = String::new();
    for task in tasks.iter().filter(|t| t.status != TaskStatus::Descartada) {
        let mark = if task.status == TaskStatus::Hecha {
            "x"
        } else {
            " "
        };
        out.push_str(&format!("- [{mark}] {}", task.title.trim()));
        if let Some(owner) = task.owner.as_deref().filter(|o| !o.trim().is_empty()) {
            out.push_str(&trf!(es: " · Responsable: {owner}", en: " · Owner: {owner}"));
        }
        if let Some(due) = task_due_label(task) {
            out.push_str(&trf!(es: " · Fecha: {due}", en: " · Due: {due}"));
        }
        out.push('\n');
    }
    out
}

/// Plain text of a full summary (for "Copiar"), chapter by chapter.
fn complete_text(complete: &Complete) -> String {
    let mut out = String::new();
    for (i, chapter) in complete.chapters.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!("{}\n", chapter.title.trim()));
        if !chapter.discussion.trim().is_empty() {
            out.push_str(&format!("{}\n", chapter.discussion.trim()));
        }
        for (heading, list) in [
            (
                tr!(es: "Alternativas", en: "Alternatives"),
                &chapter.alternatives,
            ),
            (tr!(es: "Acuerdos", en: "Agreements"), &chapter.agreements),
            (
                tr!(es: "Preguntas abiertas", en: "Open questions"),
                &chapter.open_questions,
            ),
        ] {
            if !list.is_empty() {
                out.push_str(&format!("\n{heading}\n"));
                for item in list {
                    out.push_str(&format!("- {item}\n"));
                }
            }
        }
    }
    out
}

fn reason_line(reason: &str) -> String {
    trf!(es: "Motivo: {reason}", en: "Reason: {reason}")
}

/// Plain text of one decision with its reasons (for its own "Copiar").
fn decision_text(d: &DecisionItem) -> String {
    let mut out = d.text.trim().to_string();
    for reason in &d.reasons {
        out.push('\n');
        out.push_str(&reason_line(reason));
    }
    out
}

/// Plain text of every decision, grouped by state (for "Copiar todas").
fn decisions_text(decisions: &Decisions) -> String {
    let mut out = String::new();
    for state in DecisionState::ALL {
        let items: Vec<_> = decisions
            .decisions
            .iter()
            .filter(|d| d.state == state)
            .collect();
        if items.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("{}\n", state.label()));
        for d in items {
            out.push_str(&format!("- {}\n", d.text.trim()));
            for reason in &d.reasons {
                out.push_str(&format!("  {}\n", reason_line(reason)));
            }
        }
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
    transcription_language: &str,
) -> Result<AskResult, String> {
    let db = Database::open(&db_path.to_path_buf()).map_err(|_| {
        tr!(es: "No se pudo abrir la biblioteca.", en: "Couldn't open the library.").to_string()
    })?;
    let context = search::retrieve_context(
        db.conn(),
        question,
        scope,
        ask::MAX_HITS,
        ask::CONTEXT_CHARS,
    )
    .map_err(|_| {
        tr!(es: "No se pudo buscar en las reuniones.", en: "Couldn't search the meetings.")
            .to_string()
    })?;
    if context.is_empty() {
        return Ok(AskResult::not_found());
    }
    let backend = backend
        .ok_or_else(|| {
            tr!(es: "La IA local no está lista.", en: "Local AI isn't ready.").to_string()
        })?
        .map_err(|e| e.to_string())?;
    let mut titles = HashMap::new();
    let mut names: HashMap<i64, VoiceNames> = HashMap::new();
    let mut languages = Vec::new();
    for c in &context {
        let rid = c.segment.recording_id;
        if let std::collections::hash_map::Entry::Vacant(slot) = titles.entry(rid) {
            if let Ok(Some(entry)) = db.get_recording(rid) {
                slot.insert(display_title(&entry).to_string());
                languages.push(entry.language.clone());
            }
            names.insert(rid, voices::load(db.conn(), rid).unwrap_or_default());
        }
    }
    let language = ask::answer_language(&languages, transcription_language, crate::i18n::lang());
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
        &language,
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with_lang, Lang};

    fn point(text: &str) -> EvidencePoint {
        EvidencePoint {
            text: text.to_string(),
            segment_ids: vec![1],
            quote: String::new(),
        }
    }

    fn sample() -> Executive {
        Executive {
            objective: Some("Plan".to_string()),
            points: vec![point("Uno")],
            agreements: Vec::new(),
            risks: Vec::new(),
            next_step: Some(point("Dos")),
        }
    }

    #[test]
    fn executive_text_follows_the_interface_language() {
        let es = with_lang(Lang::Es, || executive_text(&sample()));
        assert_eq!(
            es,
            "Objetivo: Plan\n\nPuntos principales\n- Uno\n\nPróximo paso: Dos\n"
        );
        let en = with_lang(Lang::En, || executive_text(&sample()));
        assert_eq!(en, "Goal: Plan\n\nKey points\n- Uno\n\nNext step: Dos\n");
    }

    fn task(title: &str, status: TaskStatus, owner: Option<&str>, due: Option<&str>) -> ActionRow {
        ActionRow {
            id: 1,
            recording_id: 1,
            artifact_id: 1,
            title: title.to_string(),
            owner: owner.map(str::to_string),
            due_text: due.map(str::to_string),
            due_date: None,
            status,
            segment_ids: vec![1],
            quote: String::new(),
        }
    }

    #[test]
    fn tasks_text_is_a_checklist_without_discarded_tasks() {
        let tasks = [
            task(
                "Enviar acta",
                TaskStatus::Aceptada,
                Some("Ana"),
                Some("el viernes"),
            ),
            task("Revisar presupuesto", TaskStatus::Hecha, None, None),
            task("Idea descartada", TaskStatus::Descartada, None, None),
            task(
                "Llamar al cliente",
                TaskStatus::Sugerida,
                Some("Luis"),
                None,
            ),
        ];
        let refs: Vec<&ActionRow> = tasks.iter().collect();
        let es = with_lang(Lang::Es, || tasks_text(&refs));
        assert_eq!(
            es,
            "- [ ] Enviar acta · Responsable: Ana · Fecha: el viernes\n\
             - [x] Revisar presupuesto\n\
             - [ ] Llamar al cliente · Responsable: Luis\n"
        );
        let en = with_lang(Lang::En, || tasks_text(&refs[..1]));
        assert_eq!(en, "- [ ] Enviar acta · Owner: Ana · Due: el viernes\n");
        assert_eq!(tasks_text(&[]), "");
    }

    fn chapter() -> crate::notebook::model::Chapter {
        crate::notebook::model::Chapter {
            title: "Presupuesto".to_string(),
            start_segment_id: 1,
            end_segment_id: 2,
            discussion: "Se revisaron los costes.".to_string(),
            alternatives: vec!["Recortar".to_string()],
            agreements: Vec::new(),
            open_questions: vec!["¿Quién aprueba?".to_string()],
        }
    }

    #[test]
    fn complete_text_follows_the_interface_language() {
        let mut second = chapter();
        second.title = "Fechas".to_string();
        second.alternatives.clear();
        second.open_questions.clear();
        second.agreements = vec!["Lanzar en marzo".to_string()];
        let complete = Complete {
            chapters: vec![chapter(), second],
        };
        let es = with_lang(Lang::Es, || complete_text(&complete));
        assert_eq!(
            es,
            "Presupuesto\nSe revisaron los costes.\n\nAlternativas\n- Recortar\n\n\
             Preguntas abiertas\n- ¿Quién aprueba?\n\n\
             Fechas\nSe revisaron los costes.\n\nAcuerdos\n- Lanzar en marzo\n"
        );
        let en = with_lang(Lang::En, || {
            complete_text(&Complete {
                chapters: vec![chapter()],
            })
        });
        assert_eq!(
            en,
            "Presupuesto\nSe revisaron los costes.\n\nAlternatives\n- Recortar\n\n\
             Open questions\n- ¿Quién aprueba?\n"
        );
    }

    fn decision(text: &str, state: DecisionState, reasons: &[&str]) -> DecisionItem {
        DecisionItem {
            text: text.to_string(),
            state,
            reasons: reasons.iter().map(|r| r.to_string()).collect(),
            replaces: None,
            segment_ids: vec![1],
            quote: String::new(),
        }
    }

    #[test]
    fn decisions_text_groups_by_state_in_each_language() {
        let decisions = Decisions {
            decisions: vec![
                decision("Usar Rust", DecisionState::Propuesta, &[]),
                decision(
                    "Lanzar en marzo",
                    DecisionState::Confirmada,
                    &["Hay presupuesto"],
                ),
            ],
        };
        let es = with_lang(Lang::Es, || decisions_text(&decisions));
        assert_eq!(
            es,
            "Decisiones confirmadas\n- Lanzar en marzo\n  Motivo: Hay presupuesto\n\n\
             Propuestas sin acuerdo\n- Usar Rust\n"
        );
        let en = with_lang(Lang::En, || decisions_text(&decisions));
        assert_eq!(
            en,
            "Confirmed decisions\n- Lanzar en marzo\n  Reason: Hay presupuesto\n\n\
             Proposals without agreement\n- Usar Rust\n"
        );
        assert_eq!(decisions_text(&Decisions::default()), "");
    }

    #[test]
    fn decision_text_includes_its_reasons() {
        let d = decision(
            "Lanzar en marzo",
            DecisionState::Confirmada,
            &["Hay presupuesto"],
        );
        assert_eq!(
            with_lang(Lang::En, || decision_text(&d)),
            "Lanzar en marzo\nReason: Hay presupuesto"
        );
        let plain = decision("Usar Rust", DecisionState::Propuesta, &[]);
        assert_eq!(decision_text(&plain), "Usar Rust");
    }

    #[test]
    fn evidence_tooltip_quotes_in_each_language() {
        assert_eq!(
            with_lang(Lang::Es, || evidence_tooltip(" hola ")),
            "Escuchar este momento: «hola»"
        );
        assert_eq!(
            with_lang(Lang::En, || evidence_tooltip(" hola ")),
            "Listen to this moment: \"hola\""
        );
        assert_eq!(
            with_lang(Lang::En, || evidence_tooltip("")),
            "Listen to this moment"
        );
    }

    #[test]
    fn built_in_voice_keys_are_translated_and_names_are_kept() {
        assert_eq!(
            with_lang(Lang::En, || voice_key_label(voices::MIC)),
            "Microphone"
        );
        assert_eq!(
            with_lang(Lang::Es, || voice_key_label(voices::MIC)),
            "Micrófono"
        );
        assert_eq!(with_lang(Lang::En, || voice_key_label("Laura")), "Laura");
    }

    #[test]
    fn queued_jobs_use_the_plural_only_above_one() {
        let text = |queued: usize| {
            with_lang(Lang::En, || {
                trn!(
                    queued,
                    es: ["{queued} trabajo", "{queued} trabajos"],
                    en: ["{queued} job", "{queued} jobs"]
                )
            })
        };
        assert_eq!(text(1), "1 job");
        assert_eq!(text(2), "2 jobs");
    }
}
