//! App shell: frame loop, theme synchronisation, shortcuts and panel layout.
//!
//! egui 0.27 panel order: bottom `TopBottomPanel` first, then `SidePanel`, then
//! `CentralPanel`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Event, Key};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, NoticeKind, NoticeResponse};
use super::theme::*;
use super::{App, ShellView};
use crate::appearance::{detect_desktop_theme, resolve_theme, ResolvedTheme, ThemeMode};
use crate::shortcuts::{resolve_shortcut, FocusState, Shortcut};

/// Seconds an information notice stays before hiding itself (errors stay).
const INFO_NOTICE_SECS: f64 = 10.0;

/// Seconds between "Finalizar" and the actual stop (lets the last words be captured).
const STOP_DELAY_SECS: u64 = 3;

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Coming back from Configuración (or any other window): check again.
        let focus_regained = ctx.input(|i| i.focused) && !self.window_focused;
        self.sync_theme(ctx, frame);
        if focus_regained {
            self.recheck_health_soon(ctx);
        }
        self.poll_health(ctx);
        self.refresh_background_state(ctx);
        self.poll_capture_failure(ctx);
        self.tick_stop_countdown();

        // First-run assistant: full window, never while recording.
        if self.onboarding.is_some() && !self.is_recording() {
            self.show_onboarding(ctx);
            return;
        }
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
        self.show_purge_dialog(ctx);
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

    /// The central panel shows the detail of the selected recording.
    pub(super) fn detail_visible(&self) -> bool {
        self.shell_view == ShellView::Library
            && !self.show_recorder
            && !self.show_trash
            && self.selected_recording_id.is_some()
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

    /// A capture thread that stopped on its own: stop the recording (saving what was
    /// captured) and explain what happened, with a way to fix it.
    fn poll_capture_failure(&mut self, ctx: &egui::Context) {
        let failure = self
            .capture_error
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let Some(failure) = failure else {
            return;
        };
        if !self.is_recording() || self.is_stopping {
            return;
        }
        let has_audio = self
            .audio_buffer
            .lock()
            .map(|buffer| !buffer.is_empty())
            .unwrap_or(false);
        if has_audio {
            self.request_stop();
        } else {
            self.cancel_recording();
        }
        self.show_error_with_help(crate::health::capture_failure_message(failure, has_audio));
        self.start_health_check(ctx);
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

    /// Ctrl+K, Space, ← and →. Never while a text field has focus (typing must not
    /// trigger anything) and Space is left to a focused button.
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.pending_purge.is_some() {
            return;
        }
        let focus = FocusState {
            text_input: ctx.wants_keyboard_input(),
            widget: ctx.memory(|m| m.focused().is_some()),
        };
        let presses: Vec<(Key, egui::Modifiers)> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    Event::Key {
                        key,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } if !*repeat || matches!(key, Key::ArrowLeft | Key::ArrowRight) => {
                        Some((*key, *modifiers))
                    }
                    _ => None,
                })
                .collect()
        });
        for (key, modifiers) in presses {
            let Some(shortcut) = resolve_shortcut(key, modifiers, focus) else {
                continue;
            };
            ctx.input_mut(|i| i.consume_key(modifiers, key));
            match shortcut {
                Shortcut::FocusSearch => {
                    self.shell_view = ShellView::Library;
                    self.library_open_narrow = true;
                    self.focus_search_pending = true;
                }
                other => self.apply_player_shortcut(other),
            }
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
                // Compact windows keep Pausar/Marcar/Finalizar and shorten the rest.
                let compact = ui.available_width() < COMPACT_WIDTH;
                ui.horizontal(|ui| {
                    if !compact {
                        self.recording_status_label(ui);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.recording_controls(ui);
                        let back = if compact {
                            components::ghost_icon_button(
                                ui,
                                icons::ARROW_SQUARE_OUT,
                                "Volver a la grabación",
                            )
                        } else {
                            components::ghost_button(
                                ui,
                                Some(icons::ARROW_SQUARE_OUT),
                                "Volver a la grabación",
                            )
                        };
                        if back.clicked() {
                            self.open_recorder();
                        }
                        if compact {
                            ui.label(section(self.elapsed_label()));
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
        self.show_trash = false;
        self.show_health = false;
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

    fn sidebar_header(&mut self, ui: &mut egui::Ui) {
        let logo = self.sidebar_logo(ui.ctx());
        ui.horizontal(|ui| {
            if let Some(logo) = &logo {
                // The logo has its own circular shape on a transparent background.
                ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(LOGO_SIZE, LOGO_SIZE)));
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
                self.notice_area(ui);
                match self.shell_view {
                    ShellView::Settings => self.show_settings_central(ui),
                    ShellView::Library if self.show_recorder => self.show_recorder_view(ui),
                    ShellView::Library if self.show_health => self.show_health_view(ui),
                    ShellView::Library if self.show_trash => self.show_trash_view(ui),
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

    /// Current notice (errors, confirmations with "Deshacer"). Information hides itself
    /// after a few seconds; errors stay until closed.
    fn notice_area(&mut self, ui: &mut egui::Ui) {
        let Some(notice) = self.notice.clone() else {
            return;
        };
        if notice.kind == NoticeKind::Info {
            let now = ui.input(|i| i.time);
            let shown_at = *self.notice_shown_at.get_or_insert(now);
            if now - shown_at > INFO_NOTICE_SECS {
                self.notice = None;
                self.notice_shown_at = None;
                return;
            }
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(INFO_NOTICE_SECS));
        }
        let action = if !notice.undo_trash.is_empty() {
            Some((icons::ARROW_U_UP_LEFT, "Deshacer"))
        } else if notice.open_health {
            Some((icons::LIFEBUOY, "Ver cómo arreglarlo"))
        } else {
            None
        };
        let response = ui
            .scope(|ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                components::notice_banner(ui, notice.kind, &notice.text, action)
            })
            .inner;
        ui.add_space(SPACE_12);
        match response {
            NoticeResponse::None => {}
            NoticeResponse::Dismissed => {
                self.notice = None;
                self.notice_shown_at = None;
            }
            NoticeResponse::Action => {
                self.notice = None;
                self.notice_shown_at = None;
                if notice.open_health {
                    self.open_health(ui.ctx());
                } else {
                    self.restore_from_trash(&notice.undo_trash);
                }
            }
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
