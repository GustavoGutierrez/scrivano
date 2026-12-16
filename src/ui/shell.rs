//! App shell: frame loop, theme synchronisation, shortcuts and panel layout.
//!
//! egui 0.27 panel order: bottom `TopBottomPanel` first, then `SidePanel`, then
//! `CentralPanel`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui::{self, Event, Key};
use egui_phosphor::regular as icons;

use super::components::{self, NoticeKind, NoticeResponse};
use super::theme::*;
use super::{App, ShellView};
use crate::appearance::{detect_desktop_theme, resolve_theme, ResolvedTheme, ThemeMode};
use crate::shortcuts::{FocusState, Shortcut};

/// Seconds an information notice stays before hiding itself (errors stay).
const INFO_NOTICE_SECS: f64 = 10.0;

/// Longest wait for the background worker when the app closes.
const WORKER_EXIT_WAIT: Duration = Duration::from_secs(3);

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Coming back from Configuración (or any other window): check again.
        let focus_regained = ctx.input(|i| i.focused) && !self.window_focused;
        self.sync_theme(ctx, frame);
        self.sync_scale(ctx);
        self.sync_language();
        if focus_regained {
            self.recheck_health_soon(ctx);
        }
        self.poll_health(ctx);
        self.refresh_background_state(ctx);
        self.poll_bridge();
        self.poll_capture(ctx);
        self.poll_audio_test(ctx);
        self.poll_audio_export(ctx);
        self.auto_purge_trash();
        // Show requests (tray, second launch) and closing while recording.
        self.apply_window_policy(ctx);

        // First-run assistant: full window, never while recording.
        if self.onboarding.is_some() && !self.is_recording() {
            self.show_onboarding(ctx);
            return;
        }
        // Terms of Use not accepted (set up before they were shown, or a new version):
        // ask once before anything else. Nothing records until then.
        if !self.terms_accepted() && !self.is_recording() {
            self.show_terms_screen(ctx);
            return;
        }
        self.handle_shortcuts(ctx);

        let narrow = ctx.screen_rect().width() < NARROW_WINDOW_WIDTH;
        if !narrow {
            self.library_open_narrow = false;
        }

        if self.capture_started() && !self.recorder_visible() {
            self.show_recording_strip(ctx);
        }
        if !narrow || self.library_open_narrow {
            self.show_sidebar(ctx);
        }
        self.show_central(ctx, narrow);
        self.show_purge_dialog(ctx);
        self.show_settings_leave_dialog(ctx);
        self.show_close_dialog(ctx);
        self.consent_dialog(ctx);
        self.end_frame_previews();
    }

    /// Closing the app: the background worker puts its running job back in the queue
    /// and stops (waiting a few seconds at most); the job resumes on the next start.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(worker) = self.worker.take() {
            worker.shutdown_and_wait(WORKER_EXIT_WAIT);
        }
    }
}

impl App {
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
        let mode = self.theme_mode_shown();
        if focused && !self.window_focused && mode == ThemeMode::System {
            self.desktop_theme = detect_desktop_theme();
        }
        self.window_focused = focused;

        let eframe_theme = frame.info().system_theme;
        let from_eframe = eframe_theme.map(|t| match t {
            eframe::Theme::Dark => ResolvedTheme::Dark,
            eframe::Theme::Light => ResolvedTheme::Light,
        });
        let resolved = resolve_theme(mode, self.desktop_theme.or(from_eframe));
        let key = (resolved, eframe_theme);
        if self.applied_theme != Some(key) {
            components::apply_theme(ctx, resolved);
            self.applied_theme = Some(key);
        }
    }

    /// Interface scale (Ajustes → Sistema), applied only when the chosen value changes
    /// so the Ctrl + / Ctrl − zoom of egui keeps working in between.
    fn sync_scale(&mut self, ctx: &egui::Context) {
        let scale = self.ui_scale_shown();
        if self.sx.applied_scale != Some(scale) {
            ctx.set_zoom_factor(scale);
            self.sx.applied_scale = Some(scale);
        }
    }

    /// Interface language: set every frame (an atomic store), so a change in the
    /// settings shows on the next frame. The system locale is read once at startup.
    fn sync_language(&mut self) {
        let lang = match self.ui_language_shown() {
            crate::i18n::UiLanguage::System => self.system_lang,
            crate::i18n::UiLanguage::Es => crate::i18n::Lang::Es,
            crate::i18n::UiLanguage::En => crate::i18n::Lang::En,
        };
        crate::i18n::set_lang(lang);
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

        if self.is_recording() || is_playing_audio {
            // ~30 Hz for the live waveform/spectrum, timers and playback position.
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if self.is_busy_processing() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        self.poll_models();
        if self.models.any_downloading() {
            // Progress, speed and time left (the download threads also wake the UI).
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        if let Some(worker) = self.worker.clone() {
            worker.update_config(self.worker_config());
            // Jobs never compete with a capture: they wait until it ends.
            worker.set_paused(self.is_recording());
            if worker.take_changed() {
                self.nb.dirty = true;
                self.recordings_dirty.store(true, Ordering::SeqCst);
                self.segments_cache = None;
                self.detail_transcript = None;
            }
            if worker.activity().is_some() {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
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
    }

    /// Ctrl+K, Space, ← and →. Never while a text field has focus (typing must not
    /// trigger anything) and Space is left to a focused button.
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // Dialogs and "Cambiar atajo" (which reads the next keys itself) come first.
        if self.pending_purge.is_some() || self.sx.rebinding.is_some() || self.sx.leave.is_some() {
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
            let Some(shortcut) = self.keymap.resolve(key, modifiers, focus) else {
                continue;
            };
            ctx.input_mut(|i| i.consume_key(modifiers, key));
            self.apply_shortcut(shortcut, ctx);
        }
    }

    /// Runs a keyboard shortcut (same paths as the buttons and the tray menu).
    fn apply_shortcut(&mut self, shortcut: Shortcut, ctx: &egui::Context) {
        let recording = self.capture_started();
        match shortcut {
            Shortcut::FocusSearch if self.shell_view == ShellView::Settings => {
                self.request_leave_settings(super::settings::Leave::Search);
            }
            Shortcut::FocusSearch => {
                self.shell_view = ShellView::Library;
                self.library_open_narrow = true;
                self.focus_search_pending = true;
            }
            Shortcut::StartRecording if !recording => {
                if self.shell_view == ShellView::Settings {
                    // The draft stays: going back to Ajustes shows it unchanged.
                    self.shell_view = ShellView::Library;
                }
                self.open_recorder();
                self.begin_capture();
            }
            Shortcut::PauseResume if recording => self.toggle_pause(),
            Shortcut::AddMarker if recording && !self.capture_paused() => self.mark_moment(),
            Shortcut::FinishRecording if recording => self.finish_capture(ctx),
            Shortcut::TogglePlayback | Shortcut::SeekBack | Shortcut::SeekForward => {
                self.apply_player_shortcut(shortcut);
            }
            _ => {}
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
                                tr!(es: "Volver a la grabación", en: "Back to recording"),
                            )
                        } else {
                            components::ghost_button(
                                ui,
                                Some(icons::ARROW_SQUARE_OUT),
                                tr!(es: "Volver a la grabación", en: "Back to recording"),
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
                        ShellView::Library => tr!(es: "Mostrar biblioteca", en: "Show library"),
                        ShellView::Settings => {
                            tr!(es: "Mostrar secciones de ajustes", en: "Show settings sections")
                        }
                    };
                    if components::ghost_icon_button(ui, icons::SIDEBAR_SIMPLE, tooltip).clicked() {
                        self.library_open_narrow = true;
                    }
                    ui.add_space(SPACE_8);
                }
                self.notice_area(ui);
                if self.shell_view == ShellView::Library {
                    self.recovery_prompt(ui);
                }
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
                    tr!(
                        es: "Pulsa «Nueva grabación» para grabar tu primera reunión.",
                        en: "Press \"New recording\" to record your first meeting.",
                    )
                } else {
                    tr!(
                        es: "Elige una grabación de la biblioteca para ver su audio, texto y \
                         resúmenes.",
                        en: "Choose a recording in the library to see its audio, text and \
                         summaries.",
                    )
                };
                components::empty_state(
                    ui,
                    icons::WAVEFORM,
                    tr!(es: "Ninguna grabación abierta", en: "No recording open"),
                    message,
                );
                ui.vertical_centered(|ui| {
                    ui.add_space(SPACE_16);
                    if components::primary_button(
                        ui,
                        Some(icons::PLUS),
                        tr!(es: "Nueva grabación", en: "New recording"),
                    )
                    .clicked()
                    {
                        self.open_recorder();
                    }
                });
            }
        }
    }

    /// Current notice (errors, confirmations with "Deshacer"), shown as a toast over the top
    /// of the central panel. Information hides itself after a few seconds; errors stay
    /// until closed.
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
            Some((icons::ARROW_U_UP_LEFT, tr!(es: "Deshacer", en: "Undo")))
        } else if notice.open_health {
            Some((
                icons::LIFEBUOY,
                tr!(es: "Ver cómo arreglarlo", en: "See how to fix it"),
            ))
        } else {
            None
        };
        // Floating over the content instead of in flow: a notice that appears or hides
        // after a click (e.g. "Se copió el fragmento.") used to push the whole view down and
        // back up, so the pointer landed on another row.
        let within = ui.max_rect();
        let response = components::toast(
            ui.ctx(),
            egui::Id::new("app_notice"),
            within,
            notice.kind,
            &notice.text,
            action,
        );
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
}
