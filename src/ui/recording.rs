//! Recorder view (central panel): "Nueva grabación" pre-check, opening problems, the
//! live two-track recording, processing progress and the recovery prompt.

use eframe::egui;
use egui_phosphor::regular as icons;

use super::capture::{TrackMeterView, SOURCE_APPS};
use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::settings::device_combo;
use super::theme::*;
use super::viz;
use super::App;
use crate::capture::analysis::{LiveView, ViewNeeds};
use crate::capture::engine::{OpenState, TrackPhase};
use crate::capture::level::SignalState;
use crate::capture::{CaptureMode, TrackKind};
use crate::health::RecordingBlocker;
use crate::processing::Stage;
use crate::shortcuts::{with_shortcut, Shortcut};

/// "12/12/2026 a las 11:51" from a stored local time ("2026-12-12 11:51:33").
fn friendly_time(stored: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(stored, "%Y-%m-%d %H:%M:%S")
        .map(|t| t.format("%d/%m/%Y a las %H:%M").to_string())
        .unwrap_or_else(|_| stored.to_string())
}

/// Icon and colour of a track.
pub(super) fn track_style(p: &Palette, track: TrackKind) -> (&'static str, egui::Color32) {
    match track {
        TrackKind::Mic => (icons::MICROPHONE, p.track_mic),
        TrackKind::System => (icons::SPEAKER_HIGH, p.track_system),
    }
}

/// Icon and colour of a signal state (always shown next to its text).
fn signal_style(p: &Palette, state: SignalState) -> (&'static str, egui::Color32) {
    match state {
        SignalState::Signal => (icons::CHECK_CIRCLE, p.action),
        SignalState::Waiting => (icons::HOURGLASS, p.text_secondary),
        SignalState::Silence => (icons::SPEAKER_SIMPLE_SLASH, p.warning),
        SignalState::Clipping => (icons::WARNING, p.destructive),
        SignalState::Disconnected => (icons::WARNING_CIRCLE, p.destructive),
        SignalState::Muted => (icons::MICROPHONE_SLASH, p.warning),
    }
}

/// How a track row draws its live part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RowStyle {
    pub live_view: LiveView,
    /// Numbers only, no animated bars ("Reducir movimiento").
    pub reduce_motion: bool,
    /// Segmented meter before the readout (recording card); the settings previews show
    /// only the readout, like the mockup.
    pub meter: bool,
}

/// One track row: icon + name + device and the state in words, then the waveform or
/// spectrum, the segmented meter and the dBFS readout. Paused rows are cleared.
pub(super) fn track_row(ui: &mut egui::Ui, view: &TrackMeterView, style: RowStyle) {
    let p = palette(ui);
    let (glyph, color) = track_style(p, view.track);
    let name = view.track.speaker_label();
    ui.horizontal(|ui| {
        components::icon_text(
            ui,
            glyph,
            name,
            IconTextStyle::body(ui.visuals().text_color()).icon_color(color),
        );
        ui.label(meta(ui, super::truncate_ui_text(&view.device, 40)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (label, state_glyph, state_color) = if view.paused {
                ("En pausa", icons::PAUSE, p.warning)
            } else {
                let (g, c) = signal_style(p, view.state);
                (view.state.label(), g, c)
            };
            components::icon_text(
                ui,
                state_glyph,
                label,
                IconTextStyle::meta(p.text_secondary).icon_color(state_color),
            );
        });
    });
    if style.reduce_motion {
        let text = if view.paused {
            "Sin nivel mientras está en pausa".to_string()
        } else {
            format!(
                "Nivel {} · pico {}",
                viz::format_dbfs(view.rms_dbfs),
                viz::format_dbfs(view.peak_dbfs)
            )
        };
        ui.label(meta(ui, text));
        return;
    }
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let readout = if view.paused {
                "--".to_string()
            } else {
                viz::format_dbfs(view.rms_dbfs)
            };
            ui.allocate_ui_with_layout(
                egui::vec2(LEVEL_READOUT_WIDTH, WAVEFORM_HEIGHT),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    // Fixed column: "--" while paused must not move the meter.
                    ui.set_min_width(LEVEL_READOUT_WIDTH);
                    ui.label(meta(ui, readout));
                },
            );
            if style.meter {
                viz::segmented_meter(
                    ui,
                    view.rms_dbfs,
                    view.peak_dbfs,
                    color,
                    &format!("Nivel de {name}"),
                );
                ui.add_space(SPACE_8);
            }
            ui.with_layout(
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| match style.live_view {
                    LiveView::Waveform => {
                        viz::draw_bars(ui, &view.waveform, color, true, &format!("Onda de {name}"))
                    }
                    LiveView::Spectrum => viz::draw_bars(
                        ui,
                        &view.spectrum,
                        color,
                        false,
                        &format!("Espectro de {name}"),
                    ),
                },
            );
        });
    });
}

impl App {
    pub(super) fn show_recorder_view(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_source("recorder_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                let (heading, subtitle) = if self.capture_started() {
                    (
                        "Grabación en curso",
                        "Puedes cerrar o minimizar la ventana: la grabación continúa.",
                    )
                } else if self.is_recording() {
                    (
                        "Preparando la grabación",
                        "Comprobando el micrófono y el sonido.",
                    )
                } else {
                    (
                        "Nueva grabación",
                        "Graba una reunión, una clase o una nota de voz.",
                    )
                };
                components::screen_header(ui, heading, Some(subtitle));

                if self.job.is_some() {
                    components::card_frame(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.processing_card(ui);
                    });
                    ui.add_space(SPACE_16);
                }

                components::card_frame(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if self.capture_started() {
                        self.live_recording_card(ui);
                    } else if self.is_recording() {
                        self.opening_card(ui);
                    } else {
                        self.precheck_card(ui);
                    }
                });
            });
    }

    // ── Pre-check ───────────────────────────────────────────────────────────

    fn precheck_card(&mut self, ui: &mut egui::Ui) {
        components::field_label(ui, "Título (opcional)");
        let width = components::field_width(ui);
        components::text_input(ui, &mut self.precheck.title, width)
            .on_hover_text("Puedes cambiarlo después");
        ui.add_space(SPACE_12);

        components::field_label_help(
            ui,
            "Dónde es la reunión",
            "Solo sirve para organizar tus grabaciones. Scrivano no lo detecta por su cuenta.",
        );
        let current = self
            .precheck
            .source_app
            .and_then(|i| SOURCE_APPS.get(i))
            .copied()
            .unwrap_or("Sin indicar");
        let mut chosen = None;
        components::combo_box(ui, "precheck_source_app", body(current), width, |ui| {
            if components::combo_option(ui, self.precheck.source_app.is_none(), body("Sin indicar"))
                .clicked()
            {
                chosen = Some(None);
            }
            for (i, app) in SOURCE_APPS.iter().enumerate() {
                if components::combo_option(ui, self.precheck.source_app == Some(i), body(*app))
                    .clicked()
                {
                    chosen = Some(Some(i));
                }
            }
        });
        if let Some(choice) = chosen {
            self.precheck.source_app = choice;
        }
        ui.add_space(SPACE_12);

        self.capture_mode_picker(ui);
        ui.add_space(SPACE_12);
        self.capture_device_pickers(ui, "precheck");
        ui.add_space(SPACE_12);
        self.mic_gain_notice(ui);

        if let Some(free) = self.free_space() {
            let style = IconTextStyle::meta(palette(ui).text_secondary)
                .icon_color(palette(ui).text_secondary);
            components::icon_text(
                ui,
                icons::HARD_DRIVES,
                &crate::health::free_space_label(free),
                style,
            );
            ui.add_space(SPACE_8);
        }
        components::callout(
            ui,
            NoticeKind::Info,
            "Antes de empezar, avisa a las personas de la reunión de que vas a grabar.",
        );
        ui.add_space(SPACE_12);
        self.recording_readiness(ui);

        if self.precheck.confirm_system {
            self.system_confirmation(ui);
            return;
        }
        // One primary action per view: while a permission is missing, fixing it is.
        let kind = if self.needs_permission_guide() {
            ButtonKind::Secondary
        } else {
            ButtonKind::Primary
        };
        let tip = with_shortcut("Empezar a grabar", &self.keymap, Shortcut::StartRecording);
        if ui
            .add(
                ActionButton::new(kind, "Iniciar grabación")
                    .icon(icons::RECORD)
                    .min_width(MIN_TARGET * 6.0)
                    .tooltip(&tip),
            )
            .clicked()
        {
            self.begin_capture();
        }
    }

    /// Segmented control "Qué grabar" (persisted in the settings).
    pub(super) fn capture_mode_picker(&mut self, ui: &mut egui::Ui) {
        components::field_label_help(
            ui,
            "Qué grabar",
            "«Micrófono + sistema» graba tu voz y lo que suena en el equipo (lo que dicen los \
             demás en una videollamada) en dos pistas separadas.",
        );
        let mut mode = self.settings.capture_mode;
        let options: Vec<(CaptureMode, &str)> = [
            CaptureMode::MicAndSystem,
            CaptureMode::MicOnly,
            CaptureMode::SystemOnly,
        ]
        .iter()
        .map(|m| (*m, m.label()))
        .collect();
        if components::segmented(ui, &mut mode, &options) {
            self.settings.capture_mode = mode;
            if mode.includes(TrackKind::System) && self.recordings.is_empty() {
                self.settings.system_capture_confirmed = true;
            }
            self.persist_capture_choices();
        }
    }

    /// Microphone and output pickers for the tracks of the current mode.
    pub(super) fn capture_device_pickers(&mut self, ui: &mut egui::Ui, id: &str) {
        let mode = self.settings.capture_mode;
        if mode.includes(TrackKind::Mic) {
            components::field_label(ui, "Micrófono");
            let before = self.selected_input_index;
            device_combo(
                ui,
                &format!("{id}_input"),
                &self.input_devices,
                &mut self.selected_input_index,
            );
            if before != self.selected_input_index {
                self.persist_capture_choices();
            }
            ui.add_space(SPACE_8);
        }
        if mode.includes(TrackKind::System) {
            components::field_label_help(
                ui,
                "Sonido del equipo",
                "La salida por la que escuchas la reunión (altavoces o auriculares). Se graba \
                 lo que suena por ella.",
            );
            if self.settings.follow_default_output {
                let label = self
                    .system_source()
                    .map(|s| s.label)
                    .unwrap_or_else(|| "Salida predeterminada".to_string());
                ui.label(body(format!("La salida predeterminada ({label})")));
                ui.label(meta(
                    ui,
                    "Cámbialo en Ajustes → Audio → Opciones avanzadas.",
                ));
            } else {
                let before = self.selected_output_index;
                device_combo(
                    ui,
                    &format!("{id}_output"),
                    &self.output_devices,
                    &mut self.selected_output_index,
                );
                if before != self.selected_output_index {
                    self.persist_capture_choices();
                }
            }
        }
    }

    /// One-time question for people who recorded only the microphone before.
    fn system_confirmation(&mut self, ui: &mut egui::Ui) {
        components::callout(
            ui,
            NoticeKind::Warning,
            "Ahora Scrivano también puede grabar el sonido del equipo: lo que dicen las demás \
             personas en una videollamada. ¿Quieres grabarlo además de tu micrófono?",
        );
        ui.add_space(SPACE_8);
        ui.horizontal(|ui| {
            if components::primary_button(ui, Some(icons::RECORD), "Sí, grabar los dos").clicked()
            {
                self.answer_system_confirmation(true);
            }
            if components::secondary_button(ui, Some(icons::MICROPHONE), "Solo mi micrófono")
                .clicked()
            {
                self.answer_system_confirmation(false);
            }
        });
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
        if !crate::speech::SpeechRecognizer::model_available(self.speech.as_ref()) {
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

    // ── Opening ─────────────────────────────────────────────────────────────

    fn opening_card(&mut self, ui: &mut egui::Ui) {
        let Some(capture) = self.capture.as_ref() else {
            return;
        };
        let state = capture.metered.engine.open_state();
        let OpenState::Blocked(failed) = state else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(body("Abriendo las fuentes de sonido…"));
            });
            return;
        };
        let names: Vec<String> = failed
            .iter()
            .map(|t| {
                let device = capture
                    .metered
                    .meters
                    .iter()
                    .find(|m| m.track == *t)
                    .map(|m| m.device.clone())
                    .unwrap_or_default();
                format!("{} ({device})", t.speaker_label())
            })
            .collect();
        let available: Vec<TrackKind> = capture
            .tracks()
            .into_iter()
            .filter(|t| !failed.contains(t))
            .collect();
        components::callout(
            ui,
            NoticeKind::Error,
            &format!(
                "No se pudo abrir: {}. Comprueba que está conectado y encendido.",
                names.join(", ")
            ),
        );
        ui.add_space(SPACE_12);
        ui.horizontal_wrapped(|ui| {
            if components::primary_button(ui, Some(icons::ARROW_CLOCKWISE), "Reintentar").clicked()
            {
                self.retry_failed_tracks();
            }
            if components::secondary_button(ui, Some(icons::SLIDERS), "Elegir dispositivo")
                .clicked()
            {
                self.abandon_capture();
            }
            if let Some(track) = available.first() {
                let label = format!(
                    "Continuar solo con {}",
                    track.speaker_label().to_lowercase()
                );
                let label = if available.len() == 1 {
                    label
                } else {
                    "Continuar con las disponibles".to_string()
                };
                if components::secondary_button(ui, Some(icons::PLAY), &label).clicked() {
                    self.continue_with_available();
                }
            }
            if components::ghost_button(ui, None, "Cancelar").clicked() {
                self.abandon_capture();
            }
        });
    }

    // ── Live recording ──────────────────────────────────────────────────────

    fn live_recording_card(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            self.recording_status_label(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.recording_controls(ui);
            });
        });
        ui.add_space(SPACE_12);
        self.capture_warnings(ui);
        self.feed_live_voice_check();
        if self.mic_gain.live.is_quiet() {
            components::callout(ui, NoticeKind::Warning, crate::mic_gain::LIVE_QUIET_TEXT);
            ui.add_space(SPACE_8);
        }

        self.live_view_picker(ui);
        if let Some(capture) = self.capture.as_ref() {
            if let Some(needs) = self.viz_needs() {
                capture.metered.watch(needs);
            }
        }
        let style = self.row_style(true);
        let views = self.track_views();
        for view in &views {
            track_row(ui, view, style);
            ui.add_space(SPACE_8);
        }
        ui.add_space(SPACE_4);
        ui.horizontal(|ui| {
            if views.iter().any(|v| v.track == TrackKind::Mic) {
                let muted = self
                    .capture
                    .as_ref()
                    .is_some_and(|c| c.metered.engine.mic_muted());
                let (glyph, label, tip) = if muted {
                    (
                        icons::MICROPHONE,
                        "Activar mi pista",
                        "Tu micrófono vuelve a grabarse",
                    )
                } else {
                    (
                        icons::MICROPHONE_SLASH,
                        "Silenciar mi pista",
                        "Tu micrófono graba silencio hasta que lo actives; el resto sigue",
                    )
                };
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, label)
                            .icon(glyph)
                            .tooltip(tip),
                    )
                    .clicked()
                {
                    self.toggle_mic_mute();
                }
            }
            let confirm = self.capture.as_ref().is_some_and(|c| c.discard_confirm);
            let label = if confirm {
                "Sí, descartar"
            } else {
                "Descartar"
            };
            if ui
                .add(
                    ActionButton::new(ButtonKind::GhostDanger, label)
                        .icon(icons::TRASH)
                        .tooltip("Detiene la grabación y la borra sin guardarla"),
                )
                .clicked()
            {
                self.discard_capture();
            }
            if confirm {
                ui.label(meta(ui, "Pulsa otra vez para borrar esta grabación."));
            }
        });
    }

    /// Reduced scope, sources lost, everything lost.
    pub(super) fn capture_warnings(&mut self, ui: &mut egui::Ui) {
        let Some(capture) = self.capture.as_ref() else {
            return;
        };
        let mut messages = Vec::new();
        if capture.reduced() {
            let kept: Vec<&str> = capture.tracks().iter().map(|t| t.speaker_label()).collect();
            messages.push((
                NoticeKind::Info,
                format!("Esta grabación solo incluye: {}.", kept.join(" y ")),
            ));
        }
        if capture.auto_paused {
            messages.push((
                NoticeKind::Error,
                "Se perdió el sonido de todas las fuentes, así que la grabación está en pausa. \
                 Revisa que los dispositivos estén conectados y pulsa Reanudar."
                    .to_string(),
            ));
        } else {
            for (track, status) in capture.metered.engine.statuses() {
                if let TrackPhase::Reconnecting { .. } = status.phase {
                    messages.push((
                        NoticeKind::Warning,
                        format!(
                            "Se perdió la señal de {}. Scrivano vuelve a intentarlo solo; el \
                             resto sigue grabando y el hueco quedará marcado.",
                            track.speaker_label().to_lowercase()
                        ),
                    ));
                }
            }
        }
        if capture.write_error().is_some() {
            messages.push((
                NoticeKind::Error,
                "No se puede seguir guardando el audio (¿disco lleno?). Lo grabado hasta ahora \
                 está a salvo: pulsa Finalizar."
                    .to_string(),
            ));
        }
        for (kind, text) in messages {
            components::callout(ui, kind, &text);
            ui.add_space(SPACE_8);
        }
    }

    /// Feeds the live "Voz baja" check with the microphone's level (not while paused or
    /// while the person muted their own track).
    fn feed_live_voice_check(&mut self) {
        let Some(capture) = self.capture.as_ref() else {
            return;
        };
        let silenced = capture.paused() || capture.metered.engine.mic_muted();
        let level = (!silenced)
            .then(|| {
                self.track_views()
                    .into_iter()
                    .find(|v| v.track == TrackKind::Mic)
                    .map(|v| v.rms_dbfs)
            })
            .flatten();
        self.mic_gain.feed_live(level, std::time::Instant::now());
    }

    /// Low microphone warning of Ajustes > Audio and the pre-check: the volume read from
    /// the audio server (or a quiet "Probar 10 segundos"), the button that raises it to
    /// 100 % and the outcome, read back afterwards. Nothing is changed without the button.
    pub(super) fn mic_gain_notice(&mut self, ui: &mut egui::Ui) {
        use crate::mic_gain::{can_raise, help_text, result_text, warning_text};
        if self.is_recording() {
            return;
        }
        self.refresh_mic_volume(ui.ctx());
        let Some(source) = self.mic_volume_source() else {
            return;
        };
        let volume = self.mic_gain.volume_of(&source);
        let test = self.test_voice();
        if self.mic_gain.raising() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(body("Subiendo el volumen del micrófono…"));
            });
            ui.add_space(SPACE_12);
            return;
        }
        let result = self
            .mic_gain
            .result
            .as_ref()
            .filter(|(s, _)| *s == source)
            .map(|(_, outcome)| result_text(outcome));
        if let Some((ok, text)) = &result {
            let kind = if *ok {
                NoticeKind::Info
            } else {
                NoticeKind::Error
            };
            components::callout(ui, kind, text);
            ui.add_space(SPACE_8);
        }
        let Some(text) = warning_text(volume.as_ref(), test.as_ref()) else {
            if result.is_some() {
                ui.add_space(SPACE_4);
            }
            return;
        };
        let key = (source.clone(), volume.map(|v| v.percent));
        if self.mic_gain.dismissed.as_ref() == Some(&key) {
            return;
        }
        let action = can_raise(volume.as_ref())
            .then_some((icons::SPEAKER_HIGH, "Subir volumen del micrófono"));
        match components::notice_banner(ui, NoticeKind::Warning, &text, action) {
            components::NoticeResponse::Action => self.raise_mic_volume(),
            components::NoticeResponse::Dismissed => self.mic_gain.dismissed = Some(key),
            components::NoticeResponse::None => {}
        }
        ui.add_space(SPACE_4);
        ui.horizontal(|ui| {
            ui.label(meta(
                ui,
                format!(
                    "Es lo mismo que subirlo en {}.",
                    crate::mic_gain::SYSTEM_SETTINGS_PATH
                ),
            ));
            components::help_tip(ui, &help_text());
        });
        ui.add_space(SPACE_12);
    }

    /// "Onda / Espectro" (saved at once), or a note when motion is reduced.
    fn live_view_picker(&mut self, ui: &mut egui::Ui) {
        if self.settings.reduce_motion {
            ui.label(meta(
                ui,
                "Movimiento reducido: se muestran solo los niveles en números.",
            ));
            ui.add_space(SPACE_8);
            return;
        }
        let options: Vec<(LiveView, &str)> =
            LiveView::ALL.iter().map(|v| (*v, v.label())).collect();
        if components::segmented(ui, &mut self.settings.live_view, &options) {
            if let Err(e) = self.settings.save() {
                eprintln!("[capture] no se pudo guardar la vista elegida: {e}");
            }
        }
        ui.add_space(SPACE_8);
    }

    /// How live track rows draw with the current settings.
    pub(super) fn row_style(&self, meter: bool) -> RowStyle {
        RowStyle {
            live_view: self.settings.live_view,
            reduce_motion: self.settings.reduce_motion,
            meter,
        }
    }

    /// What the live rows need computed, or `None` while the window is hidden (then
    /// nothing is watched and the analysis stops its waveform and FFT work).
    pub(super) fn viz_needs(&self) -> Option<ViewNeeds> {
        (!self.window_hidden).then(|| self.settings.live_view.needs(self.settings.reduce_motion))
    }

    /// Level and state of every track of the live capture.
    pub(super) fn track_views(&self) -> Vec<TrackMeterView> {
        let Some(capture) = self.capture.as_ref() else {
            return Vec::new();
        };
        let paused = capture.paused();
        capture
            .tracks()
            .into_iter()
            .map(|track| TrackMeterView::of(&capture.metered, track, paused))
            .collect()
    }

    /// Status dot, label and useful-time timer ("Grabando 00:12:41").
    pub(super) fn recording_status_label(&self, ui: &mut egui::Ui) {
        let p = palette(ui);
        let paused = self.capture_paused();
        let (color, label) = if paused {
            (p.warning, "En pausa")
        } else {
            (p.destructive, "Grabando")
        };
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(SPACE_12, SPACE_12), egui::Sense::hover());
        ui.painter()
            .circle_filled(rect.center(), SPACE_12 / 2.0, color);
        ui.label(section(label));
        ui.label(section(self.elapsed_label()).color(p.text_secondary));
        if let Some(secs) = self.recent_mark() {
            components::icon_text(
                ui,
                icons::BOOKMARK_SIMPLE,
                &format!("Marcador en {}", super::format_time_simple(secs)),
                IconTextStyle::meta(p.text_secondary).icon_color(p.action),
            );
        }
    }

    /// Useful recorded time (pauses excluded) as `mm:ss` or `hh:mm:ss`.
    pub(super) fn elapsed_label(&self) -> String {
        super::format_time_simple(self.useful_secs())
    }

    /// Pausar/Reanudar, Marcar and Finalizar (right-to-left layouts add them in reverse).
    /// Every button goes through the hub shared with the tray menu.
    pub(super) fn recording_controls(&mut self, ui: &mut egui::Ui) {
        let paused = self.capture_paused();
        // A transition sent to the engine and not confirmed yet (from here or the tray).
        let busy = self.control_pending();
        let keys = &self.keymap;
        let finish_tip = with_shortcut(
            "Detener y guardar la grabación",
            keys,
            Shortcut::FinishRecording,
        );
        let mark_tip = with_shortcut(
            "Añadir un marcador en este momento",
            keys,
            Shortcut::AddMarker,
        );
        let pause_tip = with_shortcut(
            if paused {
                "Seguir grabando"
            } else {
                "Pausar la grabación"
            },
            keys,
            Shortcut::PauseResume,
        );
        if ui
            .add(
                ActionButton::new(ButtonKind::Danger, "Finalizar")
                    .icon(icons::STOP)
                    .tooltip(&finish_tip),
            )
            .clicked()
        {
            self.finish_capture(ui.ctx());
            return;
        }
        if ui
            .add(
                ActionButton::new(ButtonKind::Secondary, "Marcar")
                    .icon(icons::BOOKMARK_SIMPLE)
                    .enabled(!paused && !busy)
                    .tooltip(&mark_tip),
            )
            .clicked()
        {
            self.mark_moment();
        }
        let (icon, label) = if paused {
            (icons::PLAY, "Reanudar")
        } else {
            (icons::PAUSE, "Pausar")
        };
        if ui
            .add(
                ActionButton::new(ButtonKind::Secondary, label)
                    .icon(icon)
                    .enabled(!busy)
                    .tooltip(&pause_tip),
            )
            .clicked()
        {
            self.toggle_pause();
        }
    }

    // ── Processing ──────────────────────────────────────────────────────────

    pub(super) fn processing_card(&mut self, ui: &mut egui::Ui) {
        let Some(job) = self.job.clone() else {
            return;
        };
        let p = palette(ui);
        let state = job.snapshot();
        let running = |ui: &mut egui::Ui, text: &str, pct: Option<i32>, color| {
            ui.label(body(text).strong());
            ui.add_space(SPACE_8);
            match pct {
                Some(pct) => components::progress_bar(ui, pct, color, text),
                None => {
                    ui.spinner();
                }
            }
        };
        match &state.stage {
            Stage::SavingAudio => running(ui, "Guardando el audio…", None, p.action),
            Stage::Done => {
                ui.label(body("Audio guardado. El texto se crea en segundo plano."));
            }
            Stage::Failed(reason) => {
                let text = if state.saved.is_some() {
                    format!("El audio está guardado, pero no se pudo preparar el texto. {reason}")
                } else {
                    format!("No se pudo guardar el audio. {reason}")
                };
                components::callout(ui, NoticeKind::Error, &text);
            }
        }
        ui.add_space(SPACE_8);
        ui.horizontal(|ui| {
            if state.stage.is_running() {
                ui.label(meta(
                    ui,
                    "Puedes revisar otras grabaciones mientras tanto. Al terminar se abrirá la \
                     nueva.",
                ));
            } else {
                if state.saved.is_some()
                    && components::secondary_button(ui, Some(icons::ARROW_CLOCKWISE), "Reintentar")
                        .clicked()
                {
                    self.retry_job(ui.ctx());
                }
                if components::ghost_button(ui, None, "Cerrar").clicked() {
                    self.dismiss_job();
                }
            }
        });
    }

    // ── Recovery ────────────────────────────────────────────────────────────

    /// "Recuperar grabación" for sessions interrupted by a crash or power cut.
    pub(super) fn recovery_prompt(&mut self, ui: &mut egui::Ui) {
        if self.recoverable.is_empty() || self.is_recording() {
            return;
        }
        let sessions = self.recoverable.clone();
        for session in sessions {
            ui.scope(|ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                let name = session
                    .title
                    .as_deref()
                    .map(|t| format!("«{t}», del "))
                    .unwrap_or_else(|| "del ".to_string());
                components::callout(
                    ui,
                    NoticeKind::Warning,
                    &format!(
                        "La grabación {name}{} se interrumpió antes de guardarse. Se puede \
                         recuperar lo que llegó a grabarse.",
                        friendly_time(&session.started_at)
                    ),
                );
                ui.add_space(SPACE_4);
                ui.horizontal(|ui| {
                    if components::primary_button(
                        ui,
                        Some(icons::ARROW_COUNTER_CLOCKWISE),
                        "Recuperar grabación",
                    )
                    .clicked()
                    {
                        self.recover_session(&session.dir, ui.ctx());
                    }
                    if ui
                        .add(ActionButton::new(ButtonKind::Ghost, "Descartar").tooltip(
                            "Deja de ofrecerla. Los archivos se quedan en la carpeta de \
                                 grabaciones.",
                        ))
                        .clicked()
                    {
                        self.dismiss_recovery(&session.dir);
                    }
                });
            });
            ui.add_space(SPACE_12);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::friendly_time;

    #[test]
    fn stored_times_read_naturally() {
        assert_eq!(
            friendly_time("2026-12-12 11:51:33"),
            "12/12/2026 a las 11:51"
        );
        assert_eq!(friendly_time("ayer"), "ayer");
    }
}
