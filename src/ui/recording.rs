//! Recorder view (central panel): start, live controls, spectrum and processing progress.

use std::sync::atomic::Ordering;

use eframe::egui::{self, Sense};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::spectrum;
use super::theme::*;
use super::{truncate_ui_text, App};
use crate::health::RecordingBlocker;

impl App {
    pub(super) fn show_recorder_view(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_source("recorder_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                let (heading, subtitle) = if self.is_recording() {
                    (
                        "Grabación en curso",
                        "Puedes minimizar Scrivano: la grabación continúa.",
                    )
                } else if self.is_busy_processing() {
                    (
                        "Procesando la grabación",
                        "El audio ya está guardado. Ahora se crea el texto.",
                    )
                } else {
                    (
                        "Nueva grabación",
                        "Graba una reunión, una clase o una nota de voz.",
                    )
                };
                components::screen_header(ui, heading, Some(subtitle));

                components::card_frame(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if self.is_recording() {
                        self.live_recording_card(ui);
                    } else if self.is_busy_processing() {
                        self.processing_card(ui);
                    } else {
                        self.start_card(ui);
                    }
                });

                self.last_transcript_card(ui);
            });
    }

    fn start_card(&mut self, ui: &mut egui::Ui) {
        let source = self
            .input_devices
            .get(self.selected_input_index)
            .map(|(name, _)| truncate_ui_text(name, 60))
            .unwrap_or_else(|| "dispositivo predeterminado".to_string());
        ui.horizontal(|ui| {
            let style =
                IconTextStyle::body(ui.visuals().text_color()).icon_color(palette(ui).track_mic);
            components::icon_text(ui, icons::MICROPHONE, "Se grabará desde:", style);
            ui.label(body(source).strong());
        });
        ui.label(meta(
            ui,
            "Puedes cambiar el dispositivo en Ajustes, sección Audio.",
        ));
        ui.add_space(SPACE_16);
        self.recording_readiness(ui);
        // One primary action per view: while a permission is missing, fixing it is.
        let kind = if self.needs_permission_guide() {
            ButtonKind::Secondary
        } else {
            ButtonKind::Primary
        };
        if ui
            .add(
                ActionButton::new(kind, "Iniciar grabación")
                    .icon(icons::RECORD)
                    .min_width(MIN_TARGET * 6.0),
            )
            .clicked()
        {
            self.recording_start = Some(std::time::Instant::now());
            self.start_recording();
        }
    }

    /// Explains, before recording, what would make it fail (instead of failing silently).
    fn recording_readiness(&mut self, ui: &mut egui::Ui) {
        let blocker = self
            .health
            .report
            .as_ref()
            .and_then(|r| r.recording_blocker());
        if self.needs_permission_guide() {
            self.permission_guide(ui);
            ui.add_space(SPACE_16);
        } else if blocker == Some(RecordingBlocker::AudioServer) {
            self.readiness_notice(
                ui,
                NoticeKind::Warning,
                "Scrivano no consigue usar el sonido del equipo, así que la grabación podría \
                 quedar vacía.",
            );
        }
        if self.whisper_ctx.is_none() {
            self.readiness_notice(
                ui,
                NoticeKind::Info,
                "Falta el modelo de transcripción: se guardará el audio, pero no el texto.",
            );
        }
    }

    fn readiness_notice(&mut self, ui: &mut egui::Ui, kind: NoticeKind, text: &str) {
        components::callout(ui, kind, text);
        ui.add_space(SPACE_4);
        if components::ghost_button(ui, Some(icons::LIFEBUOY), "Ver cómo arreglarlo").clicked() {
            self.open_health(ui.ctx());
        }
        ui.add_space(SPACE_12);
    }

    fn live_recording_card(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            self.recording_status_label(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.recording_controls(ui);
            });
        });
        ui.add_space(SPACE_12);

        ui.horizontal(|ui| {
            let style =
                IconTextStyle::body(ui.visuals().text_color()).icon_color(palette(ui).track_mic);
            components::icon_text(ui, icons::MICROPHONE, "Audio", style);
        });
        if let Ok(samples) = self.waveform_buffer.lock() {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), SPECTRUM_HEIGHT),
                Sense::hover(),
            );
            let paused = self.recording_paused.load(Ordering::SeqCst);
            let empty: [f32; 0] = [];
            spectrum::paint_spectrum_bars(
                if paused { &empty } else { &samples },
                &mut self.spectrum_bars,
                &mut self.spectrum_peak,
                rect,
                ui.painter(),
                palette(ui),
            );
        }
        ui.add_space(SPACE_8);
        ui.horizontal(|ui| {
            if ui
                .add(
                    ActionButton::new(ButtonKind::GhostDanger, "Descartar")
                        .icon(icons::TRASH)
                        .tooltip("Detiene la grabación y la borra sin guardarla"),
                )
                .clicked()
            {
                self.cancel_recording();
            }
        });
    }

    fn processing_card(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui);
        if self.is_transcribing.load(Ordering::SeqCst) {
            let pct = self.transcribe_progress.load(Ordering::SeqCst).max(0);
            ui.label(body("Convirtiendo la voz en texto…").strong());
            ui.add_space(SPACE_8);
            components::progress_bar(ui, pct, p.action, "Transcripción");
        } else {
            let pct = self.ollama_progress.load(Ordering::SeqCst).max(0);
            ui.label(body("Mejorando el texto con IA local…").strong());
            ui.add_space(SPACE_8);
            components::progress_bar(ui, pct, p.info, "Mejora con IA");
        }
        ui.add_space(SPACE_8);
        ui.label(meta(
            ui,
            "Puedes revisar otras grabaciones mientras tanto. Al terminar se abrirá la nueva.",
        ));
    }

    /// Text of the last finished recording (read-only, selectable).
    fn last_transcript_card(&mut self, ui: &mut egui::Ui) {
        if self.is_recording() || self.transcript_edit.trim().is_empty() {
            return;
        }
        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::FILE_TEXT, "Última transcripción");
            let mut text = self.transcript_edit.as_str();
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .desired_width(f32::INFINITY)
                    .desired_rows(6)
                    .font(editor_font()),
            );
        });
    }
}
