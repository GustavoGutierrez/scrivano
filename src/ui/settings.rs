//! Settings screen (central panel): one shared draft for every section, "Guardar
//! cambios" / "Descartar" at the bottom, and "Guardar / Descartar / Seguir editando"
//! when leaving with unsaved changes. Navigation lives in the left panel (`library.rs`).
//!
//! The draft is a copy of the settings and of the prompts. Saving validates it, merges
//! only what it changed into the current settings (`settings_store::merge_draft`) and
//! writes the files atomically; nothing invalid is written. The theme and the scale are
//! previewed from the draft while the screen is open. Audio choices apply at once (the
//! meters need them) and "Descartar" puts back the ones from when the screen opened.
//!
//! Sections: Audio and Transcripción here, IA / Resúmenes / Prompts in
//! `settings_ai.rs`, Sistema in `settings_system.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, Align, Key, Layout, RichText};
use egui_phosphor::regular as icons;

use crate::appearance::ThemeMode;
use crate::audio_devices::AppSettings;
use crate::capture::{CaptureMode, TrackKind};
use crate::folder_picker::PickOutcome;
use crate::model_catalog::{self, ModelFile, SpeedReport};
use crate::models::catalog::ModelKind;
use crate::notebook::embedded::SpeedTest;
use crate::notebook::llm::ConnectionCheck;
use crate::notebook::model::ArtifactKind;
use crate::notebook::openai_compat::ServerCheck;
use crate::notebook::prompts::{self, PromptStore, PromptText};
use crate::settings_store::{self, TranscribeWhen, LANGUAGES};
use crate::shortcuts::Shortcut;
use crate::speech::{LoadState, SpeechRecognizer};
use crate::transcription::TranscriptionLanguage;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::theme::*;
use super::{truncate_ui_text, App, SettingsSection, ShellView};

/// Where the person wanted to go when the unsaved-changes dialog opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leave {
    /// "Volver a grabaciones".
    Library,
    /// Ctrl+K: the library search.
    Search,
}

/// Audio choices when the screen opened (they apply at once; "Descartar" restores them).
#[derive(Debug, Clone, PartialEq)]
struct AudioSnapshot {
    capture_mode: CaptureMode,
    follow_default_output: bool,
    input: Option<String>,
    output: Option<String>,
}

/// The shared draft of the settings screen.
pub(super) struct Draft {
    pub(super) baseline: AppSettings,
    pub(super) settings: AppSettings,
    prompts_baseline: HashMap<ArtifactKind, PromptText>,
    pub(super) prompts: HashMap<ArtifactKind, PromptText>,
    audio: AudioSnapshot,
}

impl Draft {
    fn changed(&self) -> bool {
        settings_store::differs(&self.baseline, &self.settings)
            || self.prompts != self.prompts_baseline
    }
}

/// Result of a background check started from the settings screen.
pub(super) type Pending<T> = Option<Receiver<T>>;

/// Field filled by the native folder chooser (see `crate::folder_picker`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickTarget {
    RecordingsFolder,
    BackupFolder,
}

/// Settings screen state.
pub(super) struct SettingsUi {
    pub(super) draft: Option<Draft>,
    pub(super) leave: Option<Leave>,
    /// Validation problems of the last "Guardar cambios".
    issues: Vec<String>,
    /// Result of the last save or discard.
    notification: Option<(String, bool)>,
    // ── IA ────────────────────────────────────────────────────────────────────
    /// Port field while typing.
    pub(super) port_text: String,
    pub(super) connection: Pending<Result<ConnectionCheck, String>>,
    pub(super) connection_result: Option<Result<ConnectionCheck, String>>,
    pub(super) remote_confirm: bool,
    /// "Probar" of the integrated AI.
    pub(super) ai_test: Pending<Result<SpeedTest, String>>,
    pub(super) ai_test_result: Option<Result<SpeedTest, String>>,
    /// Local OpenAI-compatible server: port field and "Probar conexión".
    pub(super) server_port_text: String,
    pub(super) server_check: Pending<Result<ServerCheck, String>>,
    pub(super) server_check_result: Option<Result<ServerCheck, String>>,
    /// Remote providers: key fields, sign-ins, model lists (see `settings_remote.rs`).
    pub(super) remote: super::settings_remote::RemoteUi,
    // ── Transcripción ─────────────────────────────────────────────────────────
    bench: Option<(String, Receiver<Result<SpeedReport, String>>)>,
    bench_result: Option<(String, Result<SpeedReport, String>)>,
    // ── Prompts ───────────────────────────────────────────────────────────────
    pub(super) prompt_kind: ArtifactKind,
    // ── Sistema ───────────────────────────────────────────────────────────────
    pub(super) rebinding: Option<Shortcut>,
    pub(super) binding_error: Option<String>,
    pub(super) folder_error: Option<String>,
    /// New recordings folder waiting for "Cambiar carpeta" in the confirmation.
    pub(super) folder_confirm: Option<String>,
    /// Retention (days) waiting for confirmation.
    pub(super) retention_confirm: Option<u32>,
    pub(super) backup_dir: String,
    pub(super) backup: Pending<Result<(PathBuf, usize), String>>,
    pub(super) backup_result: Option<Result<(PathBuf, usize), String>>,
    /// Native folder chooser waiting for an answer, and which field it fills.
    pub(super) picker: Option<(PickTarget, Receiver<PickOutcome>)>,
    /// The chooser could not open for this field (the text field stays).
    pub(super) picker_unavailable: Option<PickTarget>,
    /// Last automatic emptying of the trash.
    pub(super) purge_checked: Option<Instant>,
    /// Interface scale last applied to the egui context.
    pub(super) applied_scale: Option<f32>,
}

impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            draft: None,
            leave: None,
            issues: Vec::new(),
            notification: None,
            port_text: String::new(),
            connection: None,
            connection_result: None,
            remote_confirm: false,
            ai_test: None,
            ai_test_result: None,
            server_port_text: String::new(),
            server_check: None,
            server_check_result: None,
            remote: Default::default(),
            bench: None,
            bench_result: None,
            prompt_kind: ArtifactKind::Executive,
            rebinding: None,
            binding_error: None,
            folder_error: None,
            folder_confirm: None,
            retention_confirm: None,
            // Inside a snap `$HOME` is the per-revision data folder: offer the real home.
            backup_dir: crate::snap_paths::SnapEnv::from_env()
                .map(|env| env.real_home)
                .or_else(dirs::document_dir)
                .or_else(dirs::home_dir)
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default(),
            backup: None,
            backup_result: None,
            picker: None,
            picker_unavailable: None,
            purge_checked: None,
            applied_scale: None,
        }
    }
}

/// Prompts saved in `prompts.toml`, or those set by older versions in `settings.toml`.
pub(super) fn load_prompts(settings: &AppSettings) -> PromptStore {
    PromptStore::load_from(&prompts_path()).unwrap_or_else(|| {
        PromptStore::from_legacy(
            &settings.custom_prompt_executive,
            &settings.custom_prompt_tasks,
            &settings.custom_prompt_decisions,
            &now_label(),
        )
    })
}

fn prompts_path() -> PathBuf {
    AppSettings::config_dir().join("prompts.toml")
}

fn now_label() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

/// Polls a background check; `true` while it is still running.
pub(super) fn poll<T>(pending: &mut Pending<T>, done: &mut Option<T>) -> bool {
    let Some(rx) = pending else {
        return false;
    };
    match rx.try_recv() {
        Ok(value) => {
            *done = Some(value);
            *pending = None;
            false
        }
        Err(mpsc::TryRecvError::Empty) => true,
        Err(mpsc::TryRecvError::Disconnected) => {
            *pending = None;
            false
        }
    }
}

impl App {
    // ── Draft lifecycle ─────────────────────────────────────────────────────

    fn audio_snapshot(&self) -> AudioSnapshot {
        AudioSnapshot {
            capture_mode: self.settings.capture_mode,
            follow_default_output: self.settings.follow_default_output,
            input: self.mic_source().map(|(id, _)| id),
            output: self
                .output_devices
                .get(self.selected_output_index)
                .map(|(_, id)| id.clone()),
        }
    }

    /// Creates the draft from the current settings when the screen opens.
    pub(super) fn ensure_settings_draft(&mut self) {
        if self.sx.draft.is_some() {
            return;
        }
        let prompts: HashMap<ArtifactKind, PromptText> = prompts::EDITABLE
            .into_iter()
            .map(|k| (k, self.prompts.current(k)))
            .collect();
        self.sx.port_text = self.settings.ollama_port.to_string();
        self.sx.draft = Some(Draft {
            baseline: self.settings.clone(),
            settings: self.settings.clone(),
            prompts_baseline: prompts.clone(),
            prompts,
            audio: self.audio_snapshot(),
        });
    }

    /// Unsaved changes in any section.
    pub(super) fn settings_dirty(&self) -> bool {
        self.sx
            .draft
            .as_ref()
            .is_some_and(|d| d.changed() || d.audio != self.audio_snapshot())
    }

    /// Theme to show: the draft's while the settings screen is open (preview).
    pub(super) fn theme_mode_shown(&self) -> ThemeMode {
        match (&self.sx.draft, self.shell_view) {
            (Some(d), ShellView::Settings) => d.settings.theme_mode,
            _ => self.settings.theme_mode,
        }
    }

    /// Interface language to show (previewed like the theme).
    pub(super) fn ui_language_shown(&self) -> crate::i18n::UiLanguage {
        match (&self.sx.draft, self.shell_view) {
            (Some(d), ShellView::Settings) => d.settings.ui_language,
            _ => self.settings.ui_language,
        }
    }

    /// Interface scale to show (previewed like the theme).
    pub(super) fn ui_scale_shown(&self) -> f32 {
        let scale = match (&self.sx.draft, self.shell_view) {
            (Some(d), ShellView::Settings) => d.settings.ui_scale,
            _ => self.settings.ui_scale,
        };
        if scale.is_finite() {
            scale.clamp(settings_store::UI_SCALE_MIN, settings_store::UI_SCALE_MAX)
        } else {
            1.0
        }
    }

    /// Leaving the settings screen: asks first when there are unsaved changes.
    pub(super) fn request_leave_settings(&mut self, target: Leave) {
        if self.settings_dirty() {
            self.sx.leave = Some(target);
        } else {
            self.leave_settings(target);
        }
    }

    fn leave_settings(&mut self, target: Leave) {
        self.sx.leave = None;
        self.sx.draft = None;
        self.sx.rebinding = None;
        self.sx.issues.clear();
        self.sx.notification = None;
        self.shell_view = ShellView::Library;
        if target == Leave::Search {
            self.library_open_narrow = true;
            self.focus_search_pending = true;
        }
    }

    /// "Descartar": back to the saved values (and the audio choices from the start).
    fn discard_settings_draft(&mut self) {
        if let Some(draft) = self.sx.draft.take() {
            if draft.audio != self.audio_snapshot() {
                self.restore_audio(&draft.audio);
            }
        }
        self.sx.rebinding = None;
        self.sx.remote_confirm = false;
        self.sx.folder_confirm = None;
        self.sx.retention_confirm = None;
        self.sx.folder_error = None;
        self.sx.picker_unavailable = None;
        self.sx.issues.clear();
        self.sx.notification = Some((
            tr!(es: "Cambios descartados", en: "Changes discarded").to_string(),
            false,
        ));
        self.ensure_settings_draft();
    }

    fn restore_audio(&mut self, audio: &AudioSnapshot) {
        self.settings.capture_mode = audio.capture_mode;
        self.settings.follow_default_output = audio.follow_default_output;
        if let Some(i) = audio
            .input
            .as_ref()
            .and_then(|id| self.input_devices.iter().position(|(_, d)| d == id))
        {
            self.selected_input_index = i;
        }
        if let Some(i) = audio
            .output
            .as_ref()
            .and_then(|id| self.output_devices.iter().position(|(_, d)| d == id))
        {
            self.selected_output_index = i;
        }
        self.persist_capture_choices();
        self.stop_previews();
    }

    /// "Guardar cambios": validates, writes prompts and settings, applies them.
    /// Returns `false` (and shows why) when nothing could be saved.
    fn save_settings_draft(&mut self) -> bool {
        let Some(mut draft) = self.sx.draft.take() else {
            return true;
        };
        let (host, _) = crate::ollama::normalize_endpoint(&draft.settings.ollama_host, 1);
        draft.settings.ollama_host = host;

        let mut issues: Vec<String> = settings_store::validate(&draft.settings)
            .into_iter()
            .map(|i| i.message)
            .collect();
        // Prompts are checked in memory first: nothing is written unless all is valid.
        let mut store = (*self.prompts).clone();
        let mut new_versions = Vec::new();
        let stamp = now_label();
        for kind in prompts::EDITABLE {
            let Some(text) = draft.prompts.get(&kind) else {
                continue;
            };
            if draft.prompts_baseline.get(&kind) == Some(text) {
                continue;
            }
            match store.commit(kind, text.clone(), &stamp) {
                Ok(Some(version)) => new_versions.push((kind, version)),
                Ok(None) => {}
                Err(problems) => issues.extend(
                    problems
                        .iter()
                        .map(|p| {
                            trf!(es: "Prompt «{}»: {}", en: "Prompt \"{}\": {}", kind.label(), p.message())
                        }),
                ),
            }
        }
        if !issues.is_empty() {
            self.sx.issues = issues;
            self.sx.notification = None;
            self.sx.draft = Some(draft);
            return false;
        }
        let merged = settings_store::merge_draft(&self.settings, &draft.baseline, &draft.settings);
        if !new_versions.is_empty() {
            if let Err(e) = store.save_to(&prompts_path()) {
                eprintln!("[settings] no se pudieron guardar los prompts: {e:#}");
                self.sx.notification = Some((
                    tr!(
                        es: "No se pudieron guardar los prompts. No se ha cambiado nada.",
                        en: "Could not save the prompts. Nothing was changed."
                    )
                    .to_string(),
                    true,
                ));
                self.sx.draft = Some(draft);
                return false;
            }
            if let Some(db) = &self.db {
                for (kind, version) in &new_versions {
                    if let Err(e) = prompts::mark_stale(db.conn(), *kind, *version) {
                        eprintln!("[settings] no se pudieron marcar resultados: {e}");
                    }
                }
            }
            self.prompts = Arc::new(store);
            self.nb.dirty = true;
        }
        if let Err(e) = merged.save() {
            eprintln!("[settings] no se pudieron guardar los ajustes: {e:#}");
            self.sx.notification = Some((
                tr!(
                    es: "No se pudieron guardar los ajustes. Revisa que haya espacio en el disco.",
                    en: "Could not save the settings. Check that there is free disk space."
                )
                .to_string(),
                true,
            ));
            self.sx.draft = Some(draft);
            return false;
        }
        self.apply_saved_settings(merged);
        self.sx.issues.clear();
        let message = if new_versions.is_empty() {
            tr!(es: "Cambios guardados", en: "Changes saved")
        } else {
            tr!(
                es: "Cambios guardados. Lo creado con el prompt anterior queda como desactualizado.",
                en: "Changes saved. Results made with the previous prompt are marked as outdated."
            )
        };
        self.sx.notification = Some((message.to_string(), false));
        self.ensure_settings_draft();
        true
    }

    /// Makes saved settings effective (endpoint, tray, models, shortcuts…).
    fn apply_saved_settings(&mut self, saved: AppSettings) {
        let theme_changed = saved.theme_mode != self.settings.theme_mode;
        self.settings = saved;
        crate::capture::loudness::set_voice_clarity(self.settings.voice_clarity);
        crate::ollama::set_endpoint(&self.settings.ollama_host, self.settings.ollama_port);
        crate::ollama::set_remote_allowed(self.settings.ollama_remote_allowed);
        self.consent_gate
            .set_always(self.settings.remote_send_without_asking.clone());
        self.hub.set_tray_mode(self.settings.tray_icon_mode);
        self.sync_bridge_settings();
        self.keymap = crate::shortcuts::Keymap::from_settings(&self.settings.shortcuts);
        self.ollama_port_text = self.settings.ollama_port.to_string();
        self.ollama_enabled = self.settings.ollama_enabled && self.ollama_available;
        if let Some(i) = self
            .ollama_models
            .iter()
            .position(|m| *m == self.settings.ollama_model)
        {
            self.ollama_selected_index = i;
        }
        self.speech.configure(
            Path::new(&self.settings.whisper_model),
            self.settings.whisper_use_gpu,
        );
        if theme_changed && self.settings.theme_mode == ThemeMode::System {
            self.refresh_desktop_theme();
        }
        self.free_space_checked = None;
        // The worker picks the new configuration (prompts, timeout, glossary…) up.
        self.wake_worker();
    }

    /// Immediate save for callers outside the settings screen (assistant, Jira columns).
    pub(super) fn save_settings(&mut self) {
        self.settings.input_device_id = self
            .input_devices
            .get(self.selected_input_index)
            .map(|(_, id)| id.clone());
        self.settings.output_device_id = self
            .output_devices
            .get(self.selected_output_index)
            .map(|(_, id)| id.clone());
        self.settings.ollama_enabled = self.ollama_enabled;
        if let Some(model) = self.ollama_models.get(self.ollama_selected_index) {
            self.settings.ollama_model = model.clone();
        }
        self.config_save_notification = Some(match self.settings.save() {
            Ok(()) => (
                tr!(es: "Cambios guardados", en: "Changes saved").to_string(),
                false,
            ),
            Err(e) => (
                trf!(
                    es: "No se pudieron guardar los cambios: {e}",
                    en: "Could not save the changes: {e}"
                ),
                true,
            ),
        });
    }

    // ── Screen ──────────────────────────────────────────────────────────────

    pub(super) fn show_settings_central(&mut self, ui: &mut egui::Ui) {
        self.ensure_settings_draft();
        self.poll_settings_jobs(ui.ctx());
        // "Guardar cambios" / "Descartar" stay visible at the bottom of every section.
        let p = palette(ui);
        egui::TopBottomPanel::bottom("settings_save_bar")
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(0.0, SPACE_12)),
            )
            .show_separator_line(true)
            .show_inside(ui, |ui| {
                let width = CONTENT_MAX_WIDTH.min(ui.available_width());
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| self.save_footer(ui),
                );
            });
        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .id_source("settings_content_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                let (heading, subtitle) = section_copy(self.settings_section);
                components::screen_header(ui, heading, Some(subtitle));

                match self.settings_section {
                    SettingsSection::Audio => self.render_audio_section(ui),
                    SettingsSection::Transcription => self.render_transcription_section(ui),
                    SettingsSection::Ollama => self.render_ollama_section(ui),
                    SettingsSection::Summaries => self.render_summary_section(ui),
                    SettingsSection::Prompts => self.render_prompts_section(ui),
                    SettingsSection::System => self.render_system_section(ui),
                }
                ui.add_space(SPACE_24);
            });
    }

    fn save_footer(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui);
        if !self.sx.issues.is_empty() {
            let issues = self.sx.issues.join("\n• ");
            let text = trf!(
                es: "No se ha guardado nada. Revisa esto:\n• {issues}",
                en: "Nothing was saved. Please check:\n• {issues}"
            );
            components::callout(ui, NoticeKind::Error, &text);
            ui.add_space(SPACE_12);
        }
        let dirty = self.settings_dirty();
        // Buttons on the right; the status line wraps in the space left of them.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let save_tip = if dirty {
                tr!(
                    es: "Guarda los cambios de todas las secciones",
                    en: "Saves the changes in every section"
                )
            } else {
                tr!(es: "No hay cambios que guardar", en: "No changes to save")
            };
            if ui
                .add(
                    ActionButton::new(
                        ButtonKind::Primary,
                        tr!(es: "Guardar cambios", en: "Save changes"),
                    )
                    .icon(icons::CHECK)
                    .enabled(dirty)
                    .tooltip(save_tip),
                )
                .clicked()
            {
                self.save_settings_draft();
            }
            if ui
                .add(
                    ActionButton::new(ButtonKind::Secondary, tr!(es: "Descartar", en: "Discard"))
                        .icon(icons::ARROW_U_UP_LEFT)
                        .enabled(dirty)
                        .tooltip(tr!(
                            es: "Vuelve a los valores guardados",
                            en: "Goes back to the saved values"
                        )),
                )
                .clicked()
            {
                self.discard_settings_draft();
            }
            ui.add_space(SPACE_12);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let (glyph, text, style) = if dirty {
                    let style =
                        IconTextStyle::body(ui.visuals().text_color()).icon_color(p.warning);
                    (
                        icons::PENCIL_SIMPLE,
                        tr!(es: "Hay cambios sin guardar", en: "Unsaved changes"),
                        style,
                    )
                } else if let Some((msg, is_error)) = &self.sx.notification {
                    let (glyph, color) = if *is_error {
                        (icons::WARNING_CIRCLE, p.destructive)
                    } else {
                        (icons::CHECK_CIRCLE, p.action)
                    };
                    (glyph, msg.as_str(), IconTextStyle::body(color))
                } else {
                    return;
                };
                let mut job = components::icon_text_job(glyph, text, &style);
                job.wrap.max_width = ui.available_width();
                ui.add(egui::Label::new(job).wrap(true));
            });
        });
    }

    /// "Cambios sin guardar": Guardar / Descartar / Seguir editando.
    pub(super) fn show_settings_leave_dialog(&mut self, ctx: &egui::Context) {
        let Some(target) = self.sx.leave else {
            return;
        };
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.sx.leave = None;
            return;
        }
        let mut choice = None;
        egui::Window::new(tr!(es: "Cambios sin guardar", en: "Unsaved changes"))
            .id(egui::Id::new("settings_leave_dialog"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(DIALOG_WIDTH);
                ui.label(body(tr!(
                    es: "Has cambiado ajustes que todavía no se han guardado.",
                    en: "You changed settings that are not saved yet."
                )));
                ui.add_space(SPACE_8);
                ui.label(meta(
                    ui,
                    tr!(
                        es: "«Guardar» los aplica. «Descartar» vuelve a los valores anteriores. \
                     «Seguir editando» te deja en los ajustes.",
                        en: "\"Save\" applies them. \"Discard\" goes back to the previous values. \
                     \"Keep editing\" leaves you in the settings."
                    ),
                ));
                ui.add_space(SPACE_16);
                ui.horizontal(|ui| {
                    if components::primary_button(
                        ui,
                        Some(icons::CHECK),
                        tr!(es: "Guardar", en: "Save"),
                    )
                    .clicked()
                    {
                        choice = Some(Choice::Save);
                    }
                    if components::secondary_button(
                        ui,
                        Some(icons::ARROW_U_UP_LEFT),
                        tr!(es: "Descartar", en: "Discard"),
                    )
                    .clicked()
                    {
                        choice = Some(Choice::Discard);
                    }
                    if components::ghost_button(
                        ui,
                        None,
                        tr!(es: "Seguir editando", en: "Keep editing"),
                    )
                    .clicked()
                    {
                        choice = Some(Choice::Stay);
                    }
                });
            });
        match choice {
            Some(Choice::Save) => {
                self.sx.leave = None;
                if self.save_settings_draft() {
                    self.leave_settings(target);
                }
            }
            Some(Choice::Discard) => {
                self.discard_settings_draft();
                self.leave_settings(target);
            }
            Some(Choice::Stay) => self.sx.leave = None,
            None => {}
        }
    }

    /// Results of background checks started from the settings screen.
    fn poll_settings_jobs(&mut self, ctx: &egui::Context) {
        let mut busy = false;
        if let Some((model, rx)) = &self.sx.bench {
            match rx.try_recv() {
                Ok(result) => {
                    self.sx.bench_result = Some((model.clone(), result));
                    self.sx.bench = None;
                }
                Err(mpsc::TryRecvError::Empty) => busy = true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    let stopped = Err(tr!(
                        es: "La prueba se detuvo sin resultado.",
                        en: "The test stopped without a result."
                    )
                    .to_string());
                    self.sx.bench_result = Some((model.clone(), stopped));
                    self.sx.bench = None;
                }
            }
        }
        let before = self.sx.connection.is_some();
        busy |= poll(&mut self.sx.connection, &mut self.sx.connection_result);
        if before && self.sx.connection.is_none() {
            if let Some(Ok(check)) = &self.sx.connection_result {
                self.ollama_available = true;
                self.ollama_models = check.models.iter().map(|m| m.name.clone()).collect();
            }
        }
        busy |= poll(&mut self.sx.ai_test, &mut self.sx.ai_test_result);
        busy |= poll(&mut self.sx.server_check, &mut self.sx.server_check_result);
        busy |= poll(&mut self.sx.backup, &mut self.sx.backup_result);
        busy |= self.poll_remote_tasks();
        busy |= self.poll_folder_picker();
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    // ── Audio ───────────────────────────────────────────────────────────────

    fn render_audio_section(&mut self, ui: &mut egui::Ui) {
        let recording = self.is_recording();
        if !recording {
            self.ensure_preview();
            // Live meters: keep drawing (~30 Hz) while the section is open.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                components::card_title(
                    ui,
                    icons::MICROPHONE,
                    tr!(es: "Qué se graba", en: "What is recorded"),
                );
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if ui
                        .add(
                            ActionButton::new(
                                ButtonKind::Secondary,
                                tr!(es: "Actualizar dispositivos", en: "Refresh devices"),
                            )
                            .icon(icons::ARROW_CLOCKWISE)
                            .enabled(!recording)
                            .tooltip(tr!(
                                es: "Busca de nuevo micrófonos y salidas; mantiene lo elegido",
                                en: "Looks for microphones and outputs again; keeps your choice"
                            )),
                        )
                        .clicked()
                    {
                        self.refresh_audio_devices();
                        self.stop_previews();
                    }
                });
            });
            let p = palette(ui);
            if self.input_devices.is_empty() {
                components::status_badge(
                    ui,
                    tr!(es: "No se encontró ningún micrófono", en: "No microphone found"),
                    p.warning,
                );
            } else {
                components::status_badge(
                    ui,
                    tr!(es: "Dispositivos encontrados", en: "Devices found"),
                    p.action,
                );
            }
            ui.add_space(SPACE_16);
            if recording {
                components::callout(
                    ui,
                    NoticeKind::Info,
                    tr!(
                        es: "Hay una grabación en curso: los cambios se aplicarán a la siguiente.",
                        en: "A recording is in progress: changes will apply to the next one."
                    ),
                );
                ui.add_space(SPACE_12);
            }
            ui.add_enabled_ui(!recording, |ui| {
                self.capture_mode_picker(ui);
                ui.add_space(SPACE_12);
                self.capture_device_pickers(ui, "settings");
            });
            ui.add_space(SPACE_16);
            self.mic_gain_notice(ui);
            if let Some(preview) = self.preview.as_ref() {
                if let Some(needs) = self.viz_needs() {
                    preview.watch(needs);
                }
                let style = self.row_style(false);
                for view in super::capture::TrackMeterView::all(preview) {
                    super::recording::track_row(ui, &view, style);
                    ui.add_space(SPACE_8);
                }
            }
            ui.label(meta(
                ui,
                tr!(
                    es: "Los dispositivos se aplican al momento. «Descartar» vuelve a los que tenías \
                 al abrir los ajustes.",
                    en: "Devices apply right away. \"Discard\" goes back to the ones you had \
                 when you opened the settings."
                ),
            ));
        });
        ui.add_space(SPACE_16);
        self.audio_test_card(ui, recording);
        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::WAVEFORM,
                tr!(es: "Calidad de la voz", en: "Voice quality"),
                tr!(
                    es: "Solo cambia lo que escuchas en Scrivano. La pista original del micrófono se \
                 guarda siempre sin tocar.",
                    en: "Only changes what you hear in Scrivano. The original microphone track is \
                 always kept untouched."
                ),
            );
            let mut clarity = self.settings.voice_clarity;
            if components::checkbox(ui, &mut clarity, body(tr!(es: "Voz más clara", en: "Clearer voice")))
                .on_hover_text(tr!(
                    es: "Para micrófonos de auriculares que suenan apagados: baja el retumbe y \
                     realza las consonantes. Se aplica a las grabaciones nuevas.",
                    en: "For headset microphones that sound muffled: reduces boom and \
                     brings out consonants. Applies to new recordings."
                ))
                .changed()
            {
                self.settings.voice_clarity = clarity;
                crate::capture::loudness::set_voice_clarity(clarity);
                self.persist_capture_choices();
            }
        });
        ui.add_space(SPACE_16);
        components::collapsible(
            ui,
            "audio_advanced",
            section(tr!(es: "Opciones avanzadas", en: "Advanced options")),
            false,
            |ui| {
                let mut follow = self.settings.follow_default_output;
                if components::checkbox(
                    ui,
                    &mut follow,
                    body(tr!(
                        es: "Grabar siempre la salida predeterminada del equipo",
                        en: "Always record the computer's default output"
                    )),
                )
                .on_hover_text(tr!(
                    es: "Útil si cambias a menudo entre altavoces y auriculares: se graba la salida \
                     que esté activa al empezar.",
                    en: "Useful if you often switch between speakers and headphones: the output \
                     active when you start is recorded."
                ))
                .changed()
                {
                    self.settings.follow_default_output = follow;
                    self.persist_capture_choices();
                }
                ui.add_space(SPACE_8);
                for (track, label) in [
                    (TrackKind::Mic, tr!(es: "Micrófono", en: "Microphone")),
                    (
                        TrackKind::System,
                        tr!(es: "Sonido del equipo", en: "Computer sound"),
                    ),
                ] {
                    let detail = match track {
                        TrackKind::Mic => self.mic_source().map(|(id, _)| id),
                        TrackKind::System => self.system_source().map(|s| {
                            s.monitor.unwrap_or_else(|| {
                                tr!(es: "(sin monitor)", en: "(no monitor)").to_string()
                            })
                        }),
                    };
                    if let Some(detail) = detail {
                        ui.label(meta(ui, format!("{label}: {detail}")));
                    }
                }
            },
        );
    }

    /// "Probar 10 segundos": both tracks to memory, listen to each and to the mix.
    fn audio_test_card(&mut self, ui: &mut egui::Ui, recording: bool) {
        use super::capture::{AudioTest, TrackMeterView, TEST_SECONDS};
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::PLAY_CIRCLE,
                tr!(es: "Prueba de grabación", en: "Recording test"),
                tr!(
                    es: "Graba 10 segundos para que oigas cómo queda cada pista. La prueba no se \
                 guarda: se borra al salir de esta sección.",
                    en: "Records 10 seconds so you can hear how each track sounds. The test is \
                 not kept: it is deleted when you leave this section."
                ),
            );
            match &self.audio_test {
                None => {
                    let tip = if recording {
                        tr!(es: "No disponible mientras grabas", en: "Not available while recording")
                    } else {
                        tr!(
                            es: "Habla y pon algo de sonido en el equipo durante la prueba",
                            en: "Speak and play some sound on the computer during the test"
                        )
                    };
                    if ui
                        .add(
                            ActionButton::new(
                                ButtonKind::Secondary,
                                tr!(es: "Probar 10 segundos", en: "Test 10 seconds"),
                            )
                                .icon(icons::RECORD)
                                .enabled(!recording)
                                .tooltip(tip),
                        )
                        .clicked()
                    {
                        self.start_audio_test();
                    }
                }
                Some(AudioTest::Recording { metered, started }) => {
                    let left = TEST_SECONDS.saturating_sub(started.elapsed().as_secs());
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(body(trf!(
                            es: "Grabando la prueba… quedan {left} s. Habla y pon algo de sonido.",
                            en: "Recording the test… {left} s left. Speak and play some sound."
                        )));
                    });
                    ui.add_space(SPACE_8);
                    if let Some(needs) = self.viz_needs() {
                        metered.watch(needs);
                    }
                    let style = self.row_style(false);
                    for view in TrackMeterView::all(metered) {
                        super::recording::track_row(ui, &view, style);
                        ui.add_space(SPACE_8);
                    }
                }
                Some(AudioTest::Saving(_)) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(body(tr!(
                            es: "Preparando la prueba para escucharla…",
                            en: "Getting the test ready to play…"
                        )));
                    });
                }
                Some(AudioTest::Ready { files, .. }) => {
                    let files = files.clone();
                    ui.label(body(tr!(es: "Escucha cómo ha quedado:", en: "Listen to how it sounds:")));
                    ui.add_space(SPACE_8);
                    components::control_row(ui, |ui| {
                        for file in &files {
                            #[cfg(feature = "audio-playback")]
                            if components::secondary_button(ui, Some(icons::PLAY), &file.label)
                                .clicked()
                            {
                                self.play_test_file(&file.path);
                            }
                            #[cfg(not(feature = "audio-playback"))]
                            ui.label(meta(ui, file.label.clone()));
                        }
                        if components::ghost_button(
                            ui,
                            Some(icons::TRASH),
                            tr!(es: "Descartar prueba", en: "Discard test"),
                        )
                            .clicked()
                        {
                            self.discard_audio_test();
                        }
                    });
                }
                Some(AudioTest::Failed(reason)) => {
                    let reason = reason.clone();
                    components::callout(ui, NoticeKind::Error, &reason);
                    ui.add_space(SPACE_8);
                    if components::secondary_button(
                        ui,
                        Some(icons::ARROW_CLOCKWISE),
                        tr!(es: "Reintentar", en: "Try again"),
                    )
                        .clicked()
                    {
                        self.start_audio_test();
                    }
                }
            }
        });
    }

    // ── Transcripción ───────────────────────────────────────────────────────

    fn render_transcription_section(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        self.whisper_model_card(ui, &mut draft);
        ui.add_space(SPACE_16);
        self.whisper_backend_card(ui, &mut draft);
        ui.add_space(SPACE_16);
        language_card(ui, &mut draft.settings);
        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(
                ui,
                icons::CLOCK,
                tr!(es: "Cuándo transcribir", en: "When to transcribe"),
            );
            for option in TranscribeWhen::ALL {
                let selected = draft.settings.transcribe_when == option;
                if components::radio_option(ui, selected, option.label(), option.description())
                    .clicked()
                {
                    draft.settings.transcribe_when = option;
                }
                ui.add_space(SPACE_8);
            }
        });
        self.sx.draft = Some(draft);
    }

    fn whisper_model_card(&mut self, ui: &mut egui::Ui, draft: &mut Draft) {
        let chosen_path = draft.settings.whisper_model.clone();
        let chosen_exists = Path::new(&chosen_path).is_file();
        let chosen_name = Path::new(&chosen_path)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|name| match crate::models::catalog::by_file(name) {
                Some(model) => model.display_name().to_string(),
                None => ModelFile::from_path(name, &chosen_path).display_name(),
            })
            .unwrap_or_default();
        let benchmarking = self.sx.bench.is_some();
        let recording = self.is_recording();
        let mut start_bench = false;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::WAVEFORM,
                tr!(es: "Modelo de transcripción", en: "Transcription model"),
                tr!(
                    es: "El modelo que convierte la voz en texto en tu equipo, sin internet. Se \
                 descarga una sola vez. Los más grandes entienden mejor, pero ocupan más y \
                 tardan algo más.",
                    en: "The model that turns speech into text on your computer, offline. It is \
                 downloaded once. Larger ones understand better, but take more space and \
                 are a bit slower."
                ),
            );
            if chosen_exists {
                ui.horizontal(|ui| {
                    ui.label(body(trf!(
                        es: "Modelo elegido: {chosen_name}",
                        en: "Chosen model: {chosen_name}"
                    )));
                    let tooltip = if recording {
                        tr!(es: "No disponible mientras grabas", en: "Not available while recording")
                    } else if benchmarking {
                        tr!(es: "Probando…", en: "Testing…")
                    } else {
                        tr!(
                            es: "Mide cuánto tarda en pasar a texto 30 segundos de tu última grabación",
                            en: "Measures how long it takes to transcribe 30 seconds of your last recording"
                        )
                    };
                    if ui
                        .add(
                            ActionButton::new(
                                ButtonKind::Secondary,
                                tr!(es: "Probar modelo", en: "Test model"),
                            )
                                .icon(icons::GAUGE)
                                .enabled(!recording && !benchmarking)
                                .tooltip(tooltip),
                        )
                        .clicked()
                    {
                        start_bench = true;
                    }
                });
                self.bench_result_view(ui, &chosen_path);
            } else {
                components::callout(
                    ui,
                    NoticeKind::Warning,
                    tr!(
                        es: "No hay ningún modelo instalado: Scrivano graba, pero no puede pasar la \
                     voz a texto. Descarga el recomendado.",
                        en: "No model is installed: Scrivano records, but cannot turn speech \
                     into text. Download the recommended one."
                    ),
                );
            }
            ui.add_space(SPACE_16);
            if let Some(path) =
                self.model_catalog_list(ui, ModelKind::Speech, Some(chosen_path.as_str()))
            {
                draft.settings.whisper_model = path.to_string_lossy().into_owned();
            }
        });
        if start_bench {
            self.start_benchmark(draft, &chosen_path);
        }
    }

    fn bench_result_view(&self, ui: &mut egui::Ui, model_path: &str) {
        if self.sx.bench.is_some() {
            ui.add_space(SPACE_12);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(body_secondary(
                    ui,
                    tr!(
                        es: "Probando el modelo con 30 segundos de tu última grabación… puede tardar \
                     un minuto.",
                        en: "Testing the model with 30 seconds of your last recording… this can take \
                     a minute."
                    ),
                ));
            });
            return;
        }
        let Some((path, result)) = &self.sx.bench_result else {
            return;
        };
        if path != model_path {
            return;
        }
        ui.add_space(SPACE_12);
        match result {
            Ok(report) => {
                let p = palette(ui);
                let style = IconTextStyle::section(p.text, p.action);
                components::icon_text(ui, icons::GAUGE, &report.plain_speed(), style);
                if let Some(hour) = report.hour_estimate() {
                    ui.label(body(hour));
                }
                ui.label(meta(ui, report.details()));
                ui.label(meta(
                    ui,
                    tr!(
                        es: "La velocidad no dice nada de la calidad: revisa también cómo queda el texto.",
                        en: "Speed says nothing about quality: also check how the text looks."
                    ),
                ));
            }
            Err(reason) => components::callout(ui, NoticeKind::Error, reason),
        }
    }

    fn start_benchmark(&mut self, draft: &Draft, model_path: &str) {
        let (tx, rx) = mpsc::channel();
        let loaded = if self.speech.model_path() == Path::new(model_path) {
            self.speech.loaded_context()
        } else {
            None
        };
        let path = PathBuf::from(model_path);
        let use_gpu = draft.settings.whisper_use_gpu;
        let language = TranscriptionLanguage::from_code(&draft.settings.language_default)
            .unwrap_or(TranscriptionLanguage::Spanish);
        let db_path = super::capture::db_path();
        let spawned = std::thread::Builder::new()
            .name("probar-modelo".into()) // i18n-ignore: thread name
            .spawn(move || {
                let result = crate::database::Database::open(&db_path)
                    .map_err(|_| {
                        tr!(es: "No se pudo abrir la biblioteca.", en: "Could not open the library.")
                            .to_string()
                    })
                    .and_then(|db| {
                        model_catalog::bench_samples(&db).map_err(|_| {
                            tr!(
                                es: "Graba primero una reunión: la prueba usa 30 segundos de tu \
                             última grabación con sonido.",
                                en: "Record a meeting first: the test uses 30 seconds of your \
                             last recording with sound."
                            )
                            .to_string()
                        })
                    })
                    .and_then(|samples| {
                        model_catalog::run_benchmark(&path, use_gpu, loaded, &samples, language)
                            .map_err(|e| {
                                eprintln!("[settings] Probar modelo: {e:#}");
                                tr!(
                                    es: "No se pudo cargar o usar este modelo. Comprueba que el \
                                 archivo está completo.",
                                    en: "Could not load or use this model. Check that the \
                                 file is complete."
                                )
                                .to_string()
                            })
                    });
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.sx.bench = Some((model_path.to_string(), rx));
                self.sx.bench_result = None;
            }
            Err(e) => {
                eprintln!("[settings] no se pudo iniciar la prueba: {e}");
                let failed = Err(tr!(
                    es: "No se pudo iniciar la prueba.",
                    en: "Could not start the test."
                )
                .to_string());
                self.sx.bench_result = Some((model_path.to_string(), failed));
            }
        }
    }

    fn whisper_backend_card(&mut self, ui: &mut egui::Ui, draft: &mut Draft) {
        use crate::transcription::COMPILED_GPU;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::CPU,
                tr!(es: "Procesador", en: "Processor"),
                tr!(
                    es: "Dónde se hace la transcripción. La tarjeta gráfica (GPU) suele ser mucho más \
                 rápida. Si no hay una compatible, Scrivano usa el procesador (CPU).",
                    en: "Where transcription runs. The graphics card (GPU) is usually much \
                 faster. If there is no compatible one, Scrivano uses the processor (CPU)."
                ),
            );
            let now = match self.speech.state() {
                LoadState::Loaded(backend) => trf!(
                    es: "Ahora se usa: {}",
                    en: "Now using: {}",
                    backend.label()
                ),
                LoadState::Failed(_) => tr!(
                    es: "No se pudo cargar el modelo elegido.",
                    en: "Could not load the chosen model."
                )
                .to_string(),
                LoadState::Unloaded => tr!(
                    es: "El modelo se carga al transcribir y se libera de la \
                                        memoria tras un minuto sin uso.",
                    en: "The model loads when transcribing and is freed from \
                                        memory after a minute without use."
                )
                .to_string(),
            };
            ui.label(body(now));
            ui.add_space(SPACE_8);
            match COMPILED_GPU {
                Some(gpu) => {
                    let text = trf!(
                        es: "Usar la tarjeta gráfica si está disponible ({})",
                        en: "Use the graphics card if available ({})",
                        gpu.label()
                    );
                    components::checkbox(ui, &mut draft.settings.whisper_use_gpu, body(text));
                    ui.label(meta(
                        ui,
                        tr!(
                            es: "La primera vez, Scrivano comprueba si en tu equipo es más rápida la \
                         tarjeta gráfica o el procesador, y usa la más rápida.",
                            en: "The first time, Scrivano checks whether the graphics card or the \
                         processor is faster on your computer, and uses the faster one."
                        ),
                    ));
                }
                None => {
                    ui.label(meta(
                        ui,
                        tr!(
                            es: "Esta versión de Scrivano solo usa el procesador (CPU): no incluye \
                         aceleración con tarjeta gráfica.",
                            en: "This version of Scrivano only uses the processor (CPU): it has no \
                         graphics card acceleration."
                        ),
                    ));
                }
            }
        });
    }
}

/// Buttons of the unsaved-changes dialog.
#[derive(Clone, Copy)]
enum Choice {
    Save,
    Discard,
    Stay,
}

/// Language spoken in the recordings and the glossary.
fn language_card(ui: &mut egui::Ui, settings: &mut AppSettings) {
    components::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        components::card_title_help(
            ui,
            icons::GLOBE,
            tr!(es: "Idioma de las grabaciones", en: "Language of the recordings"),
            tr!(
                es: "El idioma en el que se habla. Elegirlo bien mejora mucho el texto. «Detectar \
             automáticamente» sirve si cambias de idioma entre reuniones.",
                en: "The language spoken. Choosing it well greatly improves the text. \"Detect \
             automatically\" helps if you switch languages between meetings."
            ),
        );
        let width = components::field_width(ui);
        let current = settings.language_default.clone();
        let mut chosen = None;
        components::combo_box(
            ui,
            "language_settings",
            body(settings_store::language_label(&current)),
            width,
            |ui| {
                for (code, _) in LANGUAGES {
                    let label = settings_store::language_label(code);
                    if components::combo_option(ui, current == code, body(label)).clicked() {
                        chosen = Some(code.to_string());
                    }
                }
            },
        );
        if let Some(code) = chosen {
            settings.language_default = code;
        }
        ui.add_space(SPACE_16);
        components::field_label_help(
            ui,
            tr!(es: "Glosario", en: "Glossary"),
            tr!(
                es: "Nombres de personas, productos y palabras técnicas que se dicen en tus reuniones, \
             separados por comas. Ayudan a que se escriban bien. Se aplica a las próximas \
             transcripciones.",
                en: "Names of people, products and technical words said in your meetings, \
             separated by commas. They help get them spelled right. Applies to upcoming \
             transcriptions."
            ),
        );
        ui.add(
            egui::TextEdit::multiline(&mut settings.glossary)
                .hint_text(tr!(
                    es: "Por ejemplo: Laura, Carlos, Postgres, Scrivano",
                    en: "For example: Laura, Carlos, Postgres, Scrivano"
                ))
                .desired_rows(2)
                .desired_width(ui.available_width())
                .margin(egui::vec2(SPACE_8, SPACE_8)),
        );
        let used = settings.glossary.chars().count();
        let p = palette(ui);
        let color = if used > settings_store::GLOSSARY_MAX_CHARS {
            p.destructive
        } else {
            p.text_secondary
        };
        let count = glossary_count_label(used);
        ui.label(RichText::new(count).size(FONT_META).color(color));
    });
}

/// "120 de 2000 caracteres" under the glossary field.
fn glossary_count_label(used: usize) -> String {
    let max = settings_store::GLOSSARY_MAX_CHARS;
    trf!(es: "{used} de {max} caracteres", en: "{used} of {max} characters")
}

/// Title and one-line description of each settings section.
fn section_copy(section: SettingsSection) -> (&'static str, &'static str) {
    match section {
        SettingsSection::Audio => (
            "Audio",
            tr!(
                es: "Elige de dónde se graba el sonido.",
                en: "Choose where the sound is recorded from."
            ),
        ),
        SettingsSection::Transcription => (
            tr!(es: "Transcripción", en: "Transcription"),
            tr!(
                es: "El modelo que convierte la voz en texto, sin conexión a internet.",
                en: "The model that turns speech into text, with no internet connection."
            ),
        ),
        SettingsSection::Ollama => (
            tr!(es: "IA", en: "AI"),
            tr!(
                es: "Notas y resúmenes con IA: en tu equipo o, si lo eliges, con un servicio \
                     en internet.",
                en: "AI notes and summaries: on your computer or, if you choose, with an online \
                     service."
            ),
        ),
        SettingsSection::Summaries => (
            tr!(es: "Resúmenes", en: "Summaries"),
            tr!(
                es: "Qué se crea automáticamente al terminar cada grabación.",
                en: "What is created automatically when each recording ends."
            ),
        ),
        SettingsSection::Prompts => (
            "Prompts",
            tr!(
                es: "Las instrucciones que recibe la IA para cada tipo de resultado.",
                en: "The instructions the AI gets for each kind of result."
            ),
        ),
        SettingsSection::System => (
            tr!(es: "Sistema", en: "System"),
            tr!(
                es: "Apariencia, bandeja, atajos, carpeta, papelera y copias de seguridad.",
                en: "Appearance, tray, shortcuts, folder, trash and backups."
            ),
        ),
    }
}

/// Combo box listing `(name, id)` devices; updates `selected` on click.
pub(super) fn device_combo(
    ui: &mut egui::Ui,
    id_source: &str,
    devices: &[(String, String)],
    selected: &mut usize,
) {
    if devices.is_empty() {
        ui.label(body_secondary(
            ui,
            tr!(es: "No se encontraron dispositivos.", en: "No devices found."),
        ));
        return;
    }
    let current = devices
        .get(*selected)
        .map(|(name, _)| truncate_ui_text(name, 48))
        .unwrap_or_else(|| "—".to_string());
    let width = components::field_width(ui);
    let mut chosen = None;
    components::combo_box(
        ui,
        id_source,
        RichText::new(current).size(FONT_BODY),
        width,
        |ui| {
            for (i, (name, _)) in devices.iter().enumerate() {
                if components::combo_option(ui, i == *selected, body(truncate_ui_text(name, 70)))
                    .on_hover_text(name)
                    .clicked()
                {
                    chosen = Some(i);
                }
            }
        },
    );
    if let Some(i) = chosen {
        *selected = i;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with_lang, Lang};

    #[test]
    fn glossary_count_is_translated() {
        let max = settings_store::GLOSSARY_MAX_CHARS;
        assert_eq!(glossary_count_label(12), format!("12 de {max} caracteres"));
        let en = with_lang(Lang::En, || glossary_count_label(12));
        assert_eq!(en, format!("12 of {max} characters"));
    }

    #[test]
    fn section_titles_follow_the_language() {
        assert_eq!(section_copy(SettingsSection::Ollama).0, "IA");
        let (title, _) = with_lang(Lang::En, || section_copy(SettingsSection::Ollama));
        assert_eq!(title, "AI");
        let (title, _) = with_lang(Lang::En, || section_copy(SettingsSection::Transcription));
        assert_eq!(title, "Transcription");
    }
}
