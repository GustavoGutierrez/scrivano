//! App shell: frame loop, theme synchronisation, shortcuts and panel layout.
//!
//! egui 0.27 panel order: bottom `TopBottomPanel` first, then `SidePanel`, then
//! `CentralPanel`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind};
use super::theme::*;
use super::{App, ShellView};
use crate::appearance::{detect_desktop_theme, resolve_theme, ResolvedTheme, ThemeMode};
use crate::library_index::display_title;

/// Seconds between "Finalizar" and the actual stop (lets the last words be captured).
const STOP_DELAY_SECS: u64 = 3;

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.sync_theme(ctx, frame);
        self.refresh_background_state(ctx);
        self.tick_stop_countdown();
        self.handle_shortcuts(ctx);

        let narrow = ctx.screen_rect().width() < NARROW_WINDOW_WIDTH;
        if !narrow {
            self.library_open_narrow = false;
        }

        if self.is_recording() && !self.recorder_visible() {
            self.show_recording_strip(ctx);
        }
        if !narrow || self.library_open_narrow {
            self.show_sidebar(ctx);
        }
        self.show_central(ctx, narrow);
        self.show_delete_dialog(ctx);
    }
}

impl App {
    pub(super) fn is_recording(&self) -> bool {
        self.recording.load(Ordering::SeqCst)
    }

    pub(super) fn is_busy_processing(&self) -> bool {
        self.is_transcribing.load(Ordering::SeqCst) || self.is_improving.load(Ordering::SeqCst)
    }

    /// The central panel currently shows the recorder.
    pub(super) fn recorder_visible(&self) -> bool {
        self.shell_view == ShellView::Library && self.show_recorder
    }

    /// Applies egui visuals only when the resolved theme (or the OS theme eframe reports)
    /// changed. The desktop preference is re-read whenever the window regains focus.
    fn sync_theme(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let focused = ctx.input(|i| i.focused);
        if focused && !self.window_focused && self.settings.theme_mode == ThemeMode::System {
            self.desktop_theme = detect_desktop_theme();
        }
        self.window_focused = focused;

        let eframe_theme = frame.info().system_theme;
        let from_eframe = eframe_theme.map(|t| match t {
            eframe::Theme::Dark => ResolvedTheme::Dark,
            eframe::Theme::Light => ResolvedTheme::Light,
        });
        let resolved = resolve_theme(self.settings.theme_mode, self.desktop_theme.or(from_eframe));
        let key = (resolved, eframe_theme);
        if self.applied_theme != Some(key) {
            components::apply_theme(ctx, resolved);
            self.applied_theme = Some(key);
        }
    }

    /// Re-reads the desktop theme (used when the user picks "Sistema").
    pub(super) fn refresh_desktop_theme(&mut self) {
        self.desktop_theme = detect_desktop_theme();
    }

    fn refresh_background_state(&mut self, ctx: &egui::Context) {
        #[cfg(feature = "audio-playback")]
        if let Some(player) = self.audio_player.as_mut() {
            player.refresh();
        }

        #[cfg(feature = "audio-playback")]
        let is_playing_audio = self
            .audio_player
            .as_ref()
            .map(|p| p.is_playing())
            .unwrap_or(false);
        #[cfg(not(feature = "audio-playback"))]
        let is_playing_audio = false;

        if self.is_recording() || is_playing_audio || self.is_stopping {
            // 60 fps for the spectrum, timers and playback position.
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.is_busy_processing() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        if self.recordings_dirty.load(Ordering::SeqCst) {
            self.reload_recordings();
        }

        if self.summary_generation_complete.load(Ordering::SeqCst) {
            self.summary_generation_complete
                .store(false, Ordering::SeqCst);
            self.summaries_cache.clear();
            ctx.request_repaint();
        }

        if !self.is_recording() {
            if let Ok(shared) = self.transcript.lock() {
                if *shared != self.transcript_edit {
                    self.transcript_edit = shared.clone();
                }
            }
        }
    }

    /// Runs the stop countdown regardless of which view is visible.
    fn tick_stop_countdown(&mut self) {
        if !self.is_stopping {
            return;
        }
        let done = self
            .stop_requested_time
            .map(|t| t.elapsed().as_secs() >= STOP_DELAY_SECS)
            .unwrap_or(true);
        if done {
            self.is_stopping = false;
            self.stop_requested_time = None;
            self.select_newest_pending = true;
            self.stop_and_transcribe();
        }
    }

    /// Seconds left before the requested stop happens.
    pub(super) fn stop_seconds_left(&self) -> u64 {
        let elapsed = self
            .stop_requested_time
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(STOP_DELAY_SECS);
        STOP_DELAY_SECS.saturating_sub(elapsed)
    }

    /// "Finalizar": freezes the duration and starts the short stop countdown.
    pub(super) fn request_stop(&mut self) {
        if self.is_stopping {
            return;
        }
        self.last_recording_duration = self
            .recording_start
            .map(|s| s.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        self.is_stopping = true;
        self.stop_requested_time = Some(std::time::Instant::now());
    }

    pub(super) fn toggle_pause(&mut self) {
        if self.recording_paused.load(Ordering::SeqCst) {
            self.resume_recording();
        } else {
            self.pause_recording();
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let search = KeyboardShortcut::new(Modifiers::COMMAND, Key::K);
        if ctx.input_mut(|i| i.consume_shortcut(&search)) {
            self.shell_view = ShellView::Library;
            self.library_open_narrow = true;
            self.focus_search_pending = true;
        }
    }

    /// Persistent strip with the recording controls while another view is open.
    fn show_recording_strip(&mut self, ctx: &egui::Context) {
        let p = Palette::for_theme(self.current_theme());
        egui::TopBottomPanel::bottom("recording_strip")
            .frame(
                egui::Frame::none()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(BORDER_WIDTH, p.border))
                    .inner_margin(egui::Margin::symmetric(SPACE_16, SPACE_8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    self.recording_status_label(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.recording_controls(ui);
                        if components::ghost_button(
                            ui,
                            Some(icons::ARROW_SQUARE_OUT),
                            "Volver a la grabación",
                        )
                        .clicked()
                        {
                            self.open_recorder();
                        }
                    });
                });
            });
    }

    /// Theme currently applied (dark until the first frame applies one).
    pub(super) fn current_theme(&self) -> ResolvedTheme {
        self.applied_theme
            .map(|(theme, _)| theme)
            .unwrap_or(ResolvedTheme::Dark)
    }

    /// Opens the recorder in the central panel.
    pub(super) fn open_recorder(&mut self) {
        self.shell_view = ShellView::Library;
        self.show_recorder = true;
        self.library_open_narrow = false;
        self.cancel_rename();
    }

    fn show_sidebar(&mut self, ctx: &egui::Context) {
        let p = Palette::for_theme(self.current_theme());
        egui::SidePanel::left("library_panel")
            .resizable(true)
            .default_width(SIDEBAR_DEFAULT_WIDTH)
            .width_range(SIDEBAR_MIN_WIDTH..=SIDEBAR_MAX_WIDTH)
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::same(SPACE_16)),
            )
            .show(ctx, |ui| {
                self.sidebar_header(ui);
                ui.add_space(SPACE_16);
                match self.shell_view {
                    ShellView::Library => self.show_library_sidebar(ui),
                    ShellView::Settings => self.show_settings_nav(ui),
                }
            });
    }

    fn sidebar_header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(logo) = &self.logo {
                ui.add(
                    egui::Image::new(logo)
                        .fit_to_exact_size(egui::vec2(LOGO_SIZE, LOGO_SIZE))
                        .rounding(LOGO_SIZE / 2.0),
                );
            }
            ui.label(section("Scrivano").size(FONT_TITLE));
        });
    }

    fn show_central(&mut self, ctx: &egui::Context, narrow: bool) {
        let p = Palette::for_theme(self.current_theme());
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(SPACE_24, SPACE_16)),
            )
            .show(ctx, |ui| {
                if narrow && !self.library_open_narrow {
                    let tooltip = match self.shell_view {
                        ShellView::Library => "Mostrar biblioteca",
                        ShellView::Settings => "Mostrar secciones de ajustes",
                    };
                    if components::ghost_icon_button(ui, icons::SIDEBAR_SIMPLE, tooltip).clicked() {
                        self.library_open_narrow = true;
                    }
                    ui.add_space(SPACE_8);
                }
                match self.shell_view {
                    ShellView::Settings => self.show_settings_central(ui),
                    ShellView::Library if self.show_recorder => self.show_recorder_view(ui),
                    ShellView::Library => self.show_detail_or_empty(ui),
                }
            });
    }

    fn show_detail_or_empty(&mut self, ui: &mut egui::Ui) {
        let entry = self
            .selected_recording_id
            .and_then(|id| self.recordings.iter().find(|r| r.id == id).cloned());
        match entry {
            Some(entry) => self.show_detail(ui, &entry),
            None => {
                let message = if self.recordings.is_empty() {
                    "Pulsa «Nueva grabación» para grabar tu primera reunión."
                } else {
                    "Elige una grabación de la biblioteca para ver su audio, texto y resúmenes."
                };
                components::empty_state(ui, icons::WAVEFORM, "Ninguna grabación abierta", message);
                ui.vertical_centered(|ui| {
                    ui.add_space(SPACE_16);
                    if components::primary_button(ui, Some(icons::PLUS), "Nueva grabación")
                        .clicked()
                    {
                        self.open_recorder();
                    }
                });
            }
        }
    }

    /// Modal confirmation that names the recording and the files that will be deleted.
    fn show_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.pending_delete else {
            return;
        };
        let Some(entry) = self.recordings.iter().find(|r| r.id == id).cloned() else {
            self.pending_delete = None;
            return;
        };
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.pending_delete = None;
            return;
        }

        let name = display_title(&entry).to_string();
        let files = deletable_files(&entry.filepath);
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new("Eliminar grabación")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(FIELD_MAX_WIDTH + SPACE_32);
                ui.label(body(format!("Se eliminará «{}» de forma permanente:", name)).strong());
                ui.add_space(SPACE_8);
                for file in &files {
                    ui.label(body(format!("•  {}", file)));
                }
                ui.label(body("•  Sus resúmenes y datos en la biblioteca"));
                ui.add_space(SPACE_8);
                ui.label(meta(ui, "Esta acción no se puede deshacer."));
                ui.add_space(SPACE_16);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if components::danger_button(ui, Some(icons::TRASH), "Eliminar grabación")
                            .clicked()
                        {
                            confirmed = true;
                        }
                        if components::secondary_button(ui, None, "Cancelar").clicked() {
                            cancelled = true;
                        }
                    });
                });
            });
        if confirmed {
            self.pending_delete = None;
            self.delete_recording(id);
        } else if cancelled {
            self.pending_delete = None;
        }
    }

    /// Status dot, label and timer of the active recording.
    pub(super) fn recording_status_label(&self, ui: &mut egui::Ui) {
        let p = super::theme::palette(ui);
        let paused = self.recording_paused.load(Ordering::SeqCst);
        let (color, label) = if self.is_stopping {
            (
                p.warning,
                format!("Guardando en {} s", self.stop_seconds_left()),
            )
        } else if paused {
            (p.warning, "En pausa".to_string())
        } else {
            (p.destructive, "Grabando".to_string())
        };
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(SPACE_12, SPACE_12), egui::Sense::hover());
        ui.painter()
            .circle_filled(rect.center(), SPACE_12 / 2.0, color);
        ui.label(section(label));
        ui.label(section(self.elapsed_label()).color(p.text_secondary));
    }

    /// Elapsed recording time as `mm:ss` or `h:mm:ss`.
    pub(super) fn elapsed_label(&self) -> String {
        let secs = if self.is_stopping {
            self.last_recording_duration
        } else {
            self.recording_start
                .map(|s| s.elapsed().as_secs_f64())
                .unwrap_or(0.0)
        };
        super::format_time_simple(secs)
    }

    /// Pausar/Reanudar, Marcar and Finalizar (right-to-left layouts add them in reverse).
    pub(super) fn recording_controls(&mut self, ui: &mut egui::Ui) {
        let paused = self.recording_paused.load(Ordering::SeqCst);
        ui.add_enabled_ui(!self.is_stopping, |ui| {
            if ui
                .add(
                    ActionButton::new(ButtonKind::Danger, "Finalizar")
                        .icon(icons::STOP)
                        .tooltip("Detener y guardar la grabación"),
                )
                .clicked()
            {
                self.request_stop();
            }
            if ui
                .add(
                    ActionButton::new(ButtonKind::Secondary, "Marcar")
                        .icon(icons::BOOKMARK_SIMPLE)
                        .tooltip("Añadir un marcador en este momento"),
                )
                .clicked()
            {
                self.add_highlight_during_recording(None);
            }
            let (icon, label) = if paused {
                (icons::PLAY, "Reanudar")
            } else {
                (icons::PAUSE, "Pausar")
            };
            if components::secondary_button(ui, Some(icon), label).clicked() {
                self.toggle_pause();
            }
        });
    }
}

/// Files that a delete removes, as user-facing lines (only the ones that exist).
fn deletable_files(txt_path: &str) -> Vec<String> {
    let base = txt_path.strip_suffix(".txt").unwrap_or(txt_path);
    [
        ("Audio", format!("{}.wav", base)),
        ("Transcripción", format!("{}.txt", base)),
    ]
    .into_iter()
    .filter(|(_, path)| std::path::Path::new(path).exists())
    .map(|(kind, path)| {
        let name = std::path::Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(path);
        format!("{}: {}", kind, name)
    })
    .collect()
}
