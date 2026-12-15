//! "Estado y ayuda": the environment checks with their fixes, the guide to give Scrivano
//! its permissions (no terminal needed) and a short FAQ.
//!
//! Checks run on a background thread ([`crate::health`]) and publish their report
//! through a mutex; the UI never waits for them.

use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Layout};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::theme::*;
use super::{App, SettingsSection, ShellView};
use crate::audio_devices::{with_input_fallback, with_output_fallback};
use crate::health::{
    connect_command, default_probe, fake_flags_from_env, plug_spec, quoted, run_checks,
    summary_label, AiTarget, Check, CheckGroup, CheckId, CheckStatus, FixAction, HealthConfig,
    HealthReport, RecordingBlocker,
};
use crate::settings_store::AiProvider;
use crate::system_open::{
    open_folder_in_background, open_permissions, open_url_in_background, OpenedPage,
    PermissionLaunch, OLLAMA_DOWNLOAD_URL,
};

/// Minimum time between two automatic re-checks (focus changes can come in bursts).
const RECHECK_MIN_INTERVAL: Duration = Duration::from_secs(2);

/// State of the environment checks and of "Abrir permisos de Scrivano".
#[derive(Default)]
pub(super) struct HealthState {
    /// Last finished report.
    pub(super) report: Option<HealthReport>,
    incoming: Arc<Mutex<Option<HealthReport>>>,
    running: Arc<AtomicBool>,
    last_started: Option<Instant>,
    launch_result: Arc<Mutex<Option<PermissionLaunch>>>,
    launching: Arc<AtomicBool>,
    /// Result of the last "Abrir permisos de Scrivano".
    last_launch: Option<PermissionLaunch>,
    /// The manual steps are expanded.
    steps_open: bool,
}

impl HealthState {
    pub(super) fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
}

/// Glyph and plain label of a check state (never colour alone).
pub(super) fn status_presentation(
    status: CheckStatus,
    optional: bool,
) -> (&'static str, &'static str) {
    match (status, optional) {
        (CheckStatus::Ok, _) => (icons::CHECK_CIRCLE, tr!(es: "Correcto", en: "OK")),
        (CheckStatus::Warning | CheckStatus::Missing, true) => {
            (icons::INFO, tr!(es: "Opcional", en: "Optional"))
        }
        (CheckStatus::Warning, false) => (icons::WARNING, tr!(es: "Revisar", en: "Review")),
        (CheckStatus::Missing, false) => (icons::X_CIRCLE, tr!(es: "Falta", en: "Missing")),
        (CheckStatus::Unknown, _) => (icons::QUESTION, tr!(es: "Sin comprobar", en: "Not checked")),
    }
}

/// Button icon and label of a fix.
pub(super) fn fix_presentation(fix: FixAction) -> (&'static str, &'static str) {
    match fix {
        FixAction::OpenPermissions => (icons::SHIELD_CHECK, open_permissions_label()),
        FixAction::OpenModelsFolder => (
            icons::FOLDER_OPEN,
            tr!(es: "Abrir carpeta de modelos", en: "Open models folder"),
        ),
        FixAction::DownloadModel => (
            icons::DOWNLOAD_SIMPLE,
            tr!(es: "Descargar modelo", en: "Download model"),
        ),
        FixAction::OpenRecordingsFolder => (
            icons::FOLDER_OPEN,
            tr!(es: "Abrir carpeta", en: "Open folder"),
        ),
        FixAction::ChangeRecordingsFolder => (
            icons::GEAR,
            tr!(es: "Elegir otra carpeta", en: "Choose another folder"),
        ),
        FixAction::ChooseDevices => (
            icons::GEAR,
            tr!(es: "Elegir dispositivos", en: "Choose devices"),
        ),
        FixAction::OpenOllamaDownload => (
            icons::DOWNLOAD_SIMPLE,
            tr!(es: "Descargar Ollama", en: "Download Ollama"),
        ),
        FixAction::OpenAiSettings => (
            icons::GEAR,
            tr!(es: "Abrir ajustes de IA", en: "Open AI settings"),
        ),
        FixAction::OpenBrowserIntegration => (
            icons::GEAR,
            tr!(es: "Abrir ajustes del navegador", en: "Open browser settings"),
        ),
    }
}

/// Label of the button that opens the desktop permission page.
fn open_permissions_label() -> &'static str {
    tr!(es: "Abrir permisos de Scrivano", en: "Open Scrivano permissions")
}

/// "Comprobando…" while a check runs.
fn checking_label() -> &'static str {
    tr!(es: "Comprobando…", en: "Checking…")
}

/// "Comprobando tu equipo…" while the first report is on its way.
pub(super) fn checking_computer_label() -> &'static str {
    tr!(es: "Comprobando tu equipo…", en: "Checking your computer…")
}

/// Keeps the selected device (by id) when the list is replaced.
pub(super) fn adopt_devices(
    list: &mut Vec<(String, String)>,
    selected: &mut usize,
    fresh: Vec<(String, String)>,
    saved_id: Option<&str>,
) {
    let current = list
        .get(*selected)
        .map(|(_, id)| id.clone())
        .or_else(|| saved_id.map(str::to_string));
    *list = fresh;
    *selected = current
        .and_then(|id| list.iter().position(|(_, did)| *did == id))
        .unwrap_or(0)
        .min(list.len().saturating_sub(1));
}

impl App {
    fn health_config(&self) -> HealthConfig {
        let (ollama_host, ollama_port) = crate::ollama::endpoint();
        HealthConfig {
            recordings_folder: PathBuf::from(&self.settings.recordings_folder),
            model_path: PathBuf::from(&self.settings.whisper_model),
            model_failed: matches!(
                crate::speech::SpeechRecognizer::state(self.speech.as_ref()),
                crate::speech::LoadState::Failed(_)
            ),
            backend: match crate::speech::SpeechRecognizer::state(self.speech.as_ref()) {
                crate::speech::LoadState::Loaded(backend) => Some(backend),
                _ => None,
            },
            ollama_host,
            ollama_port,
            ai: self.ai_target(),
            bridge: self.bridge_health(),
        }
    }

    /// The chosen AI provider for its health check.
    fn ai_target(&self) -> AiTarget {
        match self.settings.ai_provider() {
            AiProvider::Embedded => {
                let model = self.settings.embedded_model();
                AiTarget::Embedded {
                    model: model.display_name().to_string(),
                    installed: self.models.installed_path(model).is_some(),
                    cpu_only: self.settings.embedded_cpu_only,
                }
            }
            AiProvider::Ollama => AiTarget::Ollama,
            AiProvider::OpenAiCompatible => AiTarget::OpenAiCompatible {
                host: self.settings.openai_host.clone(),
                port: self.settings.openai_port,
                model: self.settings.openai_model.clone(),
            },
            provider
            @ (AiProvider::RemoteOpenAi | AiProvider::OpenRouter | AiProvider::ChatGpt) => {
                let destination = match provider {
                    AiProvider::ChatGpt => "https://api.openai.com/v1".to_string(),
                    _ => {
                        crate::notebook::remote::config_for(&self.settings, &self.credentials)
                            .base_url
                    }
                };
                AiTarget::Remote {
                    provider: provider.label().to_string(),
                    destination,
                    model: self.ai_model().unwrap_or_default(),
                    configured: self.ai_ready(),
                }
            }
        }
    }

    /// Starts the checks on a background thread (no-op while one is running).
    pub(super) fn start_health_check(&mut self, ctx: &egui::Context) {
        if self.health.running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.health.last_started = Some(Instant::now());
        let config = self.health_config();
        let incoming = self.health.incoming.clone();
        let running = self.health.running.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let probe = default_probe();
            let report = run_checks(probe.as_ref(), &config);
            if let Ok(mut slot) = incoming.lock() {
                *slot = Some(report);
            }
            running.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    /// Re-checks unless a check just ran (window focus, opening "Estado y ayuda").
    pub(super) fn recheck_health_soon(&mut self, ctx: &egui::Context) {
        let recent = self
            .health
            .last_started
            .is_some_and(|t| t.elapsed() < RECHECK_MIN_INTERVAL);
        if !recent {
            self.start_health_check(ctx);
        }
    }

    /// Picks up finished checks and launcher results. Call once per frame.
    pub(super) fn poll_health(&mut self, ctx: &egui::Context) {
        if self.health.last_started.is_none() {
            self.start_health_check(ctx);
        }
        let report = self.health.incoming.lock().ok().and_then(|mut s| s.take());
        if let Some(report) = report {
            self.apply_health_report(&report);
            self.health.report = Some(report);
        }
        let launch = self
            .health
            .launch_result
            .lock()
            .ok()
            .and_then(|mut s| s.take());
        if let Some(launch) = launch {
            if launch != PermissionLaunch::Opened(OpenedPage::SystemSettings) {
                self.health.steps_open = true;
            }
            self.health.last_launch = Some(launch);
        }
    }

    /// Devices and Ollama state found by the checks replace the ones read at start-up
    /// (a permission granted later makes the real devices appear).
    fn apply_health_report(&mut self, report: &HealthReport) {
        let server_ok = report
            .get(CheckId::AudioServer)
            .is_some_and(|c| c.status == CheckStatus::Ok);
        if server_ok && !self.is_recording() && self.mic_test.is_none() {
            let to_pairs = |devices: Vec<crate::audio_devices::AudioDevice>| {
                devices.into_iter().map(|d| (d.name, d.id)).collect()
            };
            let saved_input = self.settings.input_device_id.clone();
            adopt_devices(
                &mut self.input_devices,
                &mut self.selected_input_index,
                to_pairs(with_input_fallback(report.inputs.clone())),
                saved_input.as_deref(),
            );
            let saved_output = self.settings.output_device_id.clone();
            adopt_devices(
                &mut self.output_devices,
                &mut self.selected_output_index,
                to_pairs(with_output_fallback(report.outputs.clone())),
                saved_output.as_deref(),
            );
            for device in &report.outputs {
                if let Some(monitor) = &device.monitor_source {
                    self.output_monitors
                        .insert(device.id.clone(), monitor.clone());
                }
            }
        }

        let was_available = self.ollama_available;
        self.ollama_available = report.ollama_reachable;
        if report.ollama_reachable {
            let current = self
                .ollama_models
                .get(self.ollama_selected_index)
                .cloned()
                .unwrap_or_else(|| self.settings.ollama_model.clone());
            self.ollama_models = report.ollama_models.clone();
            self.ollama_selected_index = self
                .ollama_models
                .iter()
                .position(|m| *m == current)
                .unwrap_or(0);
            if !was_available {
                self.ollama_enabled = self.settings.ollama_enabled;
            }
        }
    }

    /// Opens the desktop permission page in the background (see `system_open`).
    pub(super) fn open_permission_page(&mut self, ctx: &egui::Context) {
        if self.health.launching.swap(true, Ordering::SeqCst) {
            return;
        }
        let snap_name = self
            .health
            .report
            .as_ref()
            .and_then(|r| r.snap_name.clone())
            .unwrap_or_else(|| "scrivano".to_string());
        let fake = fake_flags_from_env();
        let slot = self.health.launch_result.clone();
        let launching = self.health.launching.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Simulated states never start real programs.
            let result = match fake {
                Some(flags) if flags.contains("no-launcher") => PermissionLaunch::NotOpened,
                Some(_) => PermissionLaunch::Opened(OpenedPage::SystemSettings),
                None => open_permissions(&snap_name),
            };
            if let Ok(mut s) = slot.lock() {
                *s = Some(result);
            }
            launching.store(false, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    pub(super) fn apply_fix(&mut self, fix: FixAction, ctx: &egui::Context) {
        match fix {
            FixAction::OpenPermissions => self.open_permission_page(ctx),
            FixAction::OpenModelsFolder => {
                let dir = self.models.store().dir().to_path_buf();
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    eprintln!("[health] no se pudo crear la carpeta de modelos: {e}");
                }
                open_folder_in_background(&dir);
            }
            FixAction::DownloadModel => self.open_settings(SettingsSection::Transcription),
            FixAction::OpenRecordingsFolder => {
                open_folder_in_background(&PathBuf::from(&self.settings.recordings_folder));
            }
            FixAction::ChangeRecordingsFolder => self.open_settings(SettingsSection::System),
            FixAction::ChooseDevices => self.open_settings(SettingsSection::Audio),
            FixAction::OpenOllamaDownload => open_url_in_background(OLLAMA_DOWNLOAD_URL),
            FixAction::OpenAiSettings => self.open_settings(SettingsSection::Ollama),
            FixAction::OpenBrowserIntegration => self.open_settings(SettingsSection::System),
        }
    }

    pub(super) fn open_settings(&mut self, section: SettingsSection) {
        self.onboarding = None;
        self.shell_view = ShellView::Settings;
        self.settings_section = section;
        self.library_open_narrow = false;
        self.cancel_rename();
    }

    /// Shows "Estado y ayuda" in the central panel and refreshes the checks.
    pub(super) fn open_health(&mut self, ctx: &egui::Context) {
        self.shell_view = ShellView::Library;
        self.show_health = true;
        self.show_trash = false;
        self.show_recorder = false;
        self.library_open_narrow = false;
        self.cancel_rename();
        self.recheck_health_soon(ctx);
    }

    /// Sidebar footer item: "Todo listo" / "Revisa N problemas" → "Estado y ayuda".
    pub(super) fn health_indicator(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui);
        let (glyph, color, label) = match &self.health.report {
            None => (
                icons::CIRCLE_NOTCH,
                p.text_secondary,
                checking_label().to_string(),
            ),
            Some(report) => match report.problem_count() {
                0 => (icons::CHECK_CIRCLE, p.action, summary_label(0)),
                n => (icons::WARNING, p.warning, summary_label(n)),
            },
        };
        let response = ui.add(
            ActionButton::new(
                ButtonKind::Nav {
                    selected: self.show_health,
                },
                &label,
            )
            .icon(glyph)
            .icon_color(color)
            .tooltip(tr!(
                es: "Estado y ayuda: permisos, sonido, modelo y preguntas frecuentes",
                en: "Status & help: permissions, sound, model and common questions"
            ))
            .full_width(),
        );
        if response.clicked() {
            self.open_health(ui.ctx());
        }
    }

    /// The whole "Estado y ayuda" view.
    pub(super) fn show_health_view(&mut self, ui: &mut egui::Ui) {
        let mut fix = None;
        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .id_source("health_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                components::screen_header(
                    ui,
                    tr!(es: "Estado y ayuda", en: "Status & help"),
                    Some(tr!(
                        es: "Comprueba que Scrivano puede grabar, transcribir y guardar en este \
                             equipo.",
                        en: "Checks that Scrivano can record, transcribe and save on this \
                             computer."
                    )),
                );
                self.health_summary_card(ui);
                ui.add_space(SPACE_16);
                if self.needs_permission_guide() {
                    self.permission_guide(ui);
                    ui.add_space(SPACE_16);
                }
                if let Some(report) = self.health.report.clone() {
                    components::card_frame(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        components::card_title(
                            ui,
                            icons::STETHOSCOPE,
                            tr!(es: "Comprobaciones", en: "Checks"),
                        );
                        for group in CheckGroup::ALL {
                            let checks: Vec<&Check> = report.group(group).collect();
                            if checks.is_empty() {
                                continue;
                            }
                            ui.add_space(SPACE_8);
                            ui.label(meta(ui, group.label().to_uppercase()).strong());
                            ui.add_space(SPACE_4);
                            for check in checks {
                                if let Some(f) =
                                    check_row(ui, check, |f| f != FixAction::OpenPermissions)
                                {
                                    fix = Some(f);
                                }
                                ui.add_space(SPACE_8);
                            }
                        }
                        technical_details(ui, &report);
                    });
                    ui.add_space(SPACE_16);
                }
                self.faq_card(ui, &mut fix);
                ui.add_space(SPACE_24);
            });
        if let Some(fix) = fix {
            self.apply_fix(fix, ui.ctx());
        }
    }

    fn health_summary_card(&mut self, ui: &mut egui::Ui) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let p = palette(ui);
            ui.horizontal(|ui| {
                let (glyph, color, text) = match &self.health.report {
                    None => (
                        icons::CIRCLE_NOTCH,
                        p.text_secondary,
                        checking_computer_label().to_string(),
                    ),
                    Some(report) => match report.problem_count() {
                        0 => (
                            icons::CHECK_CIRCLE,
                            p.action,
                            tr!(es: "Todo listo para grabar", en: "Ready to record").to_string(),
                        ),
                        n => (
                            icons::WARNING,
                            p.warning,
                            trn!(
                                n,
                                es: ["Hay {n} cosa por revisar", "Hay {n} cosas por revisar"],
                                en: ["{n} thing to review", "{n} things to review"]
                            ),
                        ),
                    },
                };
                let style = IconTextStyle::section(ui.visuals().strong_text_color(), color);
                components::icon_text(ui, glyph, &text, style);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if components::ghost_button(
                        ui,
                        Some(icons::MAGIC_WAND),
                        tr!(es: "Asistente de configuración", en: "Setup assistant"),
                    )
                    .clicked()
                    {
                        self.open_onboarding();
                    }
                    self.recheck_button(ui);
                });
            });
        });
    }

    /// "Comprobar de nuevo" (shows "Comprobando…" while a check runs).
    pub(super) fn recheck_button(&mut self, ui: &mut egui::Ui) {
        let running = self.health.is_running();
        let label = if running {
            checking_label()
        } else {
            tr!(es: "Comprobar de nuevo", en: "Check again")
        };
        if ui
            .add(
                ActionButton::new(ButtonKind::Secondary, label)
                    .icon(icons::ARROW_COUNTER_CLOCKWISE)
                    .enabled(!running),
            )
            .clicked()
        {
            self.start_health_check(ui.ctx());
        }
    }

    /// A permission (or the sound service, inside a snap) needs the user.
    pub(super) fn needs_permission_guide(&self) -> bool {
        self.health.report.as_ref().is_some_and(|r| {
            !r.missing_plugs().is_empty()
                || (r.snap_name.is_some()
                    && r.recording_blocker() == Some(RecordingBlocker::AudioServer))
        })
    }

    /// Card that explains the missing permissions and opens the desktop page for them,
    /// with illustrated manual steps when that page cannot be opened.
    pub(super) fn permission_guide(&mut self, ui: &mut egui::Ui) {
        let Some(report) = self.health.report.clone() else {
            return;
        };
        let missing = report.missing_plugs();
        let snap_name = report
            .snap_name
            .clone()
            .unwrap_or_else(|| "scrivano".to_string());
        let p = palette(ui);
        egui::Frame::none()
            .fill(p.surface)
            .stroke(egui::Stroke::new(BORDER_WIDTH, p.warning))
            .rounding(RADIUS)
            .inner_margin(egui::Margin::same(SPACE_16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let style = IconTextStyle::section(ui.visuals().strong_text_color(), p.warning);
                components::icon_text(
                    ui,
                    icons::SHIELD_CHECK,
                    tr!(es: "Scrivano necesita tu permiso", en: "Scrivano needs your permission"),
                    style,
                );
                ui.add_space(SPACE_8);
                let names: Vec<&str> = missing
                    .iter()
                    .filter_map(|plug| plug_spec(plug).map(|s| s.title()))
                    .collect();
                let text = if names.is_empty() {
                    tr!(
                        es: "Por seguridad, Ubuntu no deja que las aplicaciones usen el sonido \
                             sin tu permiso. Dáselo a Scrivano para poder grabar.",
                        en: "For safety, Ubuntu does not let apps use sound without your \
                             permission. Give it to Scrivano to record."
                    )
                    .to_string()
                } else {
                    let names = names.join(", ");
                    trf!(
                        es: "Por seguridad, Ubuntu no deja que las aplicaciones usen el sonido \
                             sin tu permiso. Falta: {names}.",
                        en: "For safety, Ubuntu does not let apps use sound without your \
                             permission. Missing: {names}."
                    )
                };
                ui.add(egui::Label::new(body(text)).wrap(true));
                ui.add_space(SPACE_12);
                ui.horizontal_wrapped(|ui| {
                    let launching = self.health.launching.load(Ordering::SeqCst);
                    let label = if launching {
                        tr!(es: "Abriendo…", en: "Opening…")
                    } else {
                        open_permissions_label()
                    };
                    if ui
                        .add(
                            ActionButton::new(ButtonKind::Primary, label)
                                .icon(icons::SHIELD_CHECK)
                                .enabled(!launching),
                        )
                        .clicked()
                    {
                        self.open_permission_page(ui.ctx());
                    }
                    self.recheck_button(ui);
                    let steps_label = if self.health.steps_open {
                        tr!(es: "Ocultar los pasos", en: "Hide the steps")
                    } else {
                        tr!(es: "Ver los pasos", en: "Show the steps")
                    };
                    if components::ghost_button(ui, Some(icons::LIST), steps_label).clicked() {
                        self.health.steps_open = !self.health.steps_open;
                    }
                });

                if let Some(launch) = self.health.last_launch {
                    ui.add_space(SPACE_12);
                    let (kind, text) = match launch {
                        PermissionLaunch::Opened(OpenedPage::SystemSettings) => (
                            NoticeKind::Info,
                            tr!(
                                es: "Se abrió «Configuración». Activa los interruptores que se \
                                     indican abajo y vuelve a Scrivano: se comprobará solo.",
                                en: "\"Settings\" is open. Turn on the switches listed below \
                                     and come back to Scrivano: it checks again by itself."
                            ),
                        ),
                        PermissionLaunch::Opened(OpenedPage::AppStore) => (
                            NoticeKind::Info,
                            tr!(
                                es: "Se abrió el Centro de aplicaciones. Si allí no ves los \
                                     permisos, sigue estos pasos:",
                                en: "The App Center is open. If you do not see the permissions \
                                     there, follow these steps:"
                            ),
                        ),
                        PermissionLaunch::NotOpened => (
                            NoticeKind::Warning,
                            tr!(
                                es: "No se pudo abrir la configuración automáticamente. Sigue \
                                     estos pasos:",
                                en: "Settings could not be opened automatically. Follow these \
                                     steps:"
                            ),
                        ),
                    };
                    components::callout(ui, kind, text);
                }

                let show_steps = self.health.steps_open
                    || self
                        .health
                        .last_launch
                        .is_some_and(|l| l == PermissionLaunch::Opened(OpenedPage::SystemSettings));
                if show_steps {
                    ui.add_space(SPACE_12);
                    manual_steps(ui, &missing);
                }

                ui.add_space(SPACE_8);
                let command = connect_command(
                    &snap_name,
                    if missing.is_empty() {
                        &["audio-record", "pulseaudio"]
                    } else {
                        &missing
                    },
                );
                components::collapsible(
                    ui,
                    "permission_details",
                    body(tr!(es: "Ver detalles", en: "Show details")),
                    false,
                    |ui| {
                        ui.add(
                            egui::Label::new(meta(
                                ui,
                                tr!(
                                    es: "Solo para usuarios avanzados: también puedes dar los \
                                         permisos desde una terminal con este comando.",
                                    en: "For advanced users only: you can also give the \
                                         permissions from a terminal with this command."
                                ),
                            ))
                            .wrap(true),
                        );
                        ui.add_space(SPACE_4);
                        ui.add(
                            egui::Label::new(egui::RichText::new(&command).font(editor_font()))
                                .wrap(true),
                        );
                        ui.add_space(SPACE_4);
                        if components::secondary_button(
                            ui,
                            Some(icons::COPY),
                            tr!(es: "Copiar comando", en: "Copy command"),
                        )
                        .clicked()
                        {
                            ui.output_mut(|o| o.copied_text = command.clone());
                        }
                    },
                );
            });
    }

    fn faq_card(&mut self, ui: &mut egui::Ui, fix: &mut Option<FixAction>) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::LIFEBUOY, tr!(es: "Ayuda", en: "Help"));
            let folder = self.settings.recordings_folder.clone();
            let record = quoted(plug_spec("audio-record").map_or("", |s| s.settings_label()));
            let play_record = quoted(plug_spec("pulseaudio").map_or("", |s| s.settings_label()));
            let entries: [(&str, String, Option<FixAction>); 6] = [
                (
                    tr!(
                        es: "¿Por qué no se oye a la otra persona?",
                        en: "Why can't I hear the other person?"
                    ),
                    tr!(
                        es: "Scrivano graba el micrófono que elijas en Ajustes, sección Audio. Si \
                             usas auriculares, la voz de la otra persona no llega al micrófono: \
                             prueba con los altavoces a un volumen moderado. Comprueba también \
                             que Scrivano tiene el permiso «Sonido del equipo».",
                        en: "Scrivano records the microphone you choose in Settings, Audio \
                             section. With headphones, the other person's voice does not reach \
                             the microphone: try the speakers at a moderate volume. Also check \
                             that Scrivano has the \"Computer sound\" permission."
                    )
                    .to_string(),
                    Some(FixAction::ChooseDevices),
                ),
                (
                    tr!(
                        es: "¿Dónde se guardan mis grabaciones?",
                        en: "Where are my recordings saved?"
                    ),
                    trf!(
                        es: "En la carpeta {folder}. Puedes cambiarla en Ajustes, sección Sistema.",
                        en: "In the folder {folder}. You can change it in Settings, System section."
                    ),
                    Some(FixAction::OpenRecordingsFolder),
                ),
                (
                    tr!(es: "¿Se envía algo a internet?", en: "Is anything sent to the internet?"),
                    tr!(
                        es: "No. La grabación, la transcripción y los resúmenes se hacen en tu \
                             equipo. La IA integrada funciona dentro de Scrivano; solo la \
                             descarga del modelo usa internet, una vez.",
                        en: "No. Recording, transcription and summaries happen on your \
                             computer. The integrated AI runs inside Scrivano; only the model \
                             download uses the internet, once."
                    )
                    .to_string(),
                    None,
                ),
                (
                    tr!(es: "¿Necesito Ollama?", en: "Do I need Ollama?"),
                    tr!(
                        es: "No. Scrivano trae una IA integrada que crea resúmenes, tareas y \
                             decisiones en tu equipo. Ollama u otro servidor local son opcionales \
                             y se eligen en Ajustes → IA. Sin IA puedes grabar y transcribir \
                             igual.",
                        en: "No. Scrivano comes with an integrated AI that writes summaries, \
                             tasks and decisions on your computer. Ollama or another local \
                             server are optional and are chosen in Settings > AI. Without AI \
                             you can still record and transcribe."
                    )
                    .to_string(),
                    Some(FixAction::OpenAiSettings),
                ),
                (
                    tr!(es: "¿Cómo doy permisos?", en: "How do I give permissions?"),
                    trf!(
                        es: "Pulsa «Abrir permisos de Scrivano» cuando falte alguno. Si no se \
                             abre nada: abre «Configuración», entra en «Aplicaciones», elige \
                             «Scrivano» y activa {record} y {play_record}.",
                        en: "Press \"Open Scrivano permissions\" when one is missing. If \
                             nothing opens: open \"Settings\", go to \"Apps\", choose \
                             \"Scrivano\" and turn on {record} and {play_record}."
                    ),
                    None,
                ),
                (
                    tr!(
                        es: "¿Tengo que avisar a quienes grabo?",
                        en: "Do I have to tell the people I record?"
                    ),
                    tr!(
                        es: "Sí. Antes de grabar, avisa a todas las personas de la reunión y \
                             pide su permiso. En muchos lugares es obligatorio.",
                        en: "Yes. Before recording, tell everyone in the meeting and ask for \
                             their permission. In many places it is required by law."
                    )
                    .to_string(),
                    None,
                ),
            ];
            for (index, (question, answer, action)) in entries.into_iter().enumerate() {
                components::collapsible(ui, ("health_faq", index), body(question), false, |ui| {
                    ui.add(egui::Label::new(body_secondary(ui, answer)).wrap(true));
                    if let Some(action) = action {
                        ui.add_space(SPACE_8);
                        let (glyph, label) = fix_presentation(action);
                        if components::secondary_button(ui, Some(glyph), label).clicked() {
                            *fix = Some(action);
                        }
                    }
                    ui.add_space(SPACE_4);
                });
            }
        });
    }
}

/// One check: state icon, title, state label, explanation and its fix button.
/// Returns the fix the user clicked. `allow` hides fixes the context offers elsewhere.
pub(super) fn check_row(
    ui: &mut egui::Ui,
    check: &Check,
    allow: impl Fn(FixAction) -> bool,
) -> Option<FixAction> {
    let p = palette(ui);
    let color = match (check.status, check.optional) {
        (CheckStatus::Ok, _) => p.action,
        (CheckStatus::Unknown, _) => p.text_secondary,
        (_, true) => p.info,
        (CheckStatus::Warning, false) => p.warning,
        (CheckStatus::Missing, false) => p.destructive,
    };
    let (glyph, label) = status_presentation(check.status, check.optional);
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            if let Some(fix) = check.fix.filter(|f| allow(*f)) {
                // Fixes of healthy checks (e.g. "Elegir dispositivos") stay discreet.
                let (icon, text) = fix_presentation(fix);
                let kind = if check.status == CheckStatus::Ok {
                    ButtonKind::Ghost
                } else {
                    ButtonKind::Secondary
                };
                if ui.add(ActionButton::new(kind, text).icon(icon)).clicked() {
                    clicked = Some(fix);
                }
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                // Rows of text only: no control-height minimum (keeps the detail close).
                ui.spacing_mut().interact_size.y = 0.0;
                ui.spacing_mut().item_spacing.y = SPACE_4;
                ui.horizontal(|ui| {
                    let style =
                        IconTextStyle::body(ui.visuals().strong_text_color()).icon_color(color);
                    components::icon_text(ui, glyph, &check.title, style);
                    components::status_badge(ui, label, color);
                });
                // Indented under the title text; a frame (not a horizontal row) so the
                // text is not centred in a full control-height row.
                egui::Frame::none()
                    .inner_margin(egui::Margin {
                        left: ICON_SIZE + SPACE_8,
                        ..Default::default()
                    })
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(meta(ui, &check.detail)).wrap(true));
                    });
            });
        });
    });
    clicked
}

/// Numbered steps to give the permissions by hand (GNOME / Ubuntu wording).
fn manual_steps(ui: &mut egui::Ui, missing: &[&str]) {
    let plugs: &[&str] = if missing.is_empty() {
        &["audio-record", "pulseaudio"]
    } else {
        missing
    };
    let switches: Vec<String> = plugs
        .iter()
        .filter_map(|plug| plug_spec(plug))
        .map(|spec| quoted(spec.settings_label()))
        .collect();
    let switches = switches.join(tr!(es: " y ", en: " and "));
    let steps = [
        (
            icons::GEAR,
            tr!(
                es: "Abre «Configuración» desde el menú de la esquina superior derecha de la \
                     pantalla.",
                en: "Open \"Settings\" from the menu in the top right corner of the screen."
            )
            .to_string(),
        ),
        (
            icons::SQUARES_FOUR,
            tr!(
                es: "Entra en «Aplicaciones» y elige «Scrivano» en la lista.",
                en: "Go to \"Apps\" and choose \"Scrivano\" in the list."
            )
            .to_string(),
        ),
        (
            icons::TOGGLE_RIGHT,
            trf!(es: "Activa {switches}.", en: "Turn on {switches}."),
        ),
        (
            icons::ARROW_COUNTER_CLOCKWISE,
            tr!(
                es: "Vuelve a Scrivano: se comprobará solo.",
                en: "Come back to Scrivano: it checks again by itself."
            )
            .to_string(),
        ),
    ];
    let p = palette(ui);
    egui::Frame::none()
        .fill(p.surface_hover)
        .rounding(RADIUS)
        .inner_margin(egui::Margin::same(SPACE_12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (index, (glyph, text)) in steps.iter().enumerate() {
                let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action);
                let mut job =
                    components::icon_text_job(glyph, &format!("{}. {}", index + 1, text), &style);
                job.wrap.max_width = ui.available_width();
                ui.add(egui::Label::new(job).wrap(true));
                ui.add_space(SPACE_4);
            }
        });
}

/// Technical lines of every check, only behind "Ver detalles técnicos".
fn technical_details(ui: &mut egui::Ui, report: &HealthReport) {
    ui.add_space(SPACE_4);
    components::collapsible(
        ui,
        "health_technical",
        body(tr!(es: "Ver detalles técnicos", en: "Show technical details")),
        false,
        |ui| {
            for check in &report.checks {
                if let Some(technical) = &check.technical {
                    ui.add(
                        egui::Label::new(meta(ui, format!("{}: {}", check.title, technical)))
                            .wrap(true),
                    );
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(ids: &[&str]) -> Vec<(String, String)> {
        ids.iter()
            .map(|id| (format!("Nombre {}", id), id.to_string()))
            .collect()
    }

    #[test]
    fn adopt_devices_keeps_the_selected_device() {
        let mut list = pairs(&["default", "mic-a"]);
        let mut selected = 1;
        adopt_devices(&mut list, &mut selected, pairs(&["mic-b", "mic-a"]), None);
        assert_eq!(list[selected].1, "mic-a");
    }

    #[test]
    fn adopt_devices_uses_the_saved_id_then_the_first() {
        let mut list = Vec::new();
        let mut selected = 0;
        adopt_devices(
            &mut list,
            &mut selected,
            pairs(&["x", "saved"]),
            Some("saved"),
        );
        assert_eq!(selected, 1);

        let mut list = pairs(&["gone"]);
        let mut selected = 0;
        adopt_devices(&mut list, &mut selected, pairs(&["x", "y"]), None);
        assert_eq!(selected, 0);
    }

    #[test]
    fn states_always_have_text() {
        assert_eq!(status_presentation(CheckStatus::Ok, false).1, "Correcto");
        assert_eq!(status_presentation(CheckStatus::Missing, false).1, "Falta");
        assert_eq!(
            status_presentation(CheckStatus::Missing, true).1,
            "Opcional"
        );
        assert_eq!(
            status_presentation(CheckStatus::Warning, false).1,
            "Revisar"
        );
        assert_eq!(
            status_presentation(CheckStatus::Unknown, false).1,
            "Sin comprobar"
        );
    }

    #[test]
    fn permission_fix_has_the_agreed_label() {
        assert_eq!(
            fix_presentation(FixAction::OpenPermissions).1,
            "Abrir permisos de Scrivano"
        );
    }

    #[test]
    fn labels_are_translated_to_english() {
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            assert_eq!(
                status_presentation(CheckStatus::Unknown, false).1,
                "Not checked"
            );
            assert_eq!(
                fix_presentation(FixAction::OpenPermissions).1,
                "Open Scrivano permissions"
            );
        });
    }
}
