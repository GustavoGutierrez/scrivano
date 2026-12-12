//! First-run assistant: four short steps in a centered card (welcome, permissions and
//! sound, transcription, optional AI). "Omitir" is always available and it never blocks
//! recording. It reopens from "Estado y ayuda" and Ajustes → Sistema.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Layout, Rect, Vec2};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::health::check_row;
use super::settings::device_combo;
use super::theme::*;
use super::App;
use crate::audio::{level_meter_percent, spawn_system_audio_recorder, CaptureErrorSlot};
use crate::health::{CheckGroup, CheckId, CheckStatus, FixAction};

/// The microphone test stops by itself after this long.
const MIC_TEST_DURATION: Duration = Duration::from_secs(20);

/// Level (0–100) above which the test says "we hear you".
const MIC_HEARD_LEVEL: i32 = 35;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingStep {
    Welcome,
    Sound,
    Transcription,
    Ai,
}

impl OnboardingStep {
    const ALL: [OnboardingStep; 4] = [
        OnboardingStep::Welcome,
        OnboardingStep::Sound,
        OnboardingStep::Transcription,
        OnboardingStep::Ai,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    fn next(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }

    fn previous(self) -> Option<Self> {
        self.index().checked_sub(1).map(|i| Self::ALL[i])
    }
}

/// A short capture of the chosen microphone to show a live level.
pub(super) struct MicTest {
    flag: Arc<AtomicBool>,
    audio: Arc<Mutex<Vec<f32>>>,
    wave: Arc<Mutex<Vec<f32>>>,
    error: CaptureErrorSlot,
    started: Instant,
    heard: bool,
}

impl App {
    /// Opens the assistant at its first step.
    pub(super) fn open_onboarding(&mut self) {
        self.onboarding = Some(OnboardingStep::Welcome);
    }

    /// Closes the assistant ("Terminar" or "Omitir") and remembers it was seen.
    fn finish_onboarding(&mut self, ctx: &egui::Context) {
        self.stop_mic_test();
        self.onboarding = None;
        self.settings.onboarding_completed = true;
        self.save_settings();
        if let Some((_, true)) = &self.config_save_notification {
            self.show_error("No se pudieron guardar los ajustes del asistente.");
        }
        self.config_save_notification = None;
        self.open_recorder();
        self.recheck_health_soon(ctx);
    }

    pub(super) fn start_mic_test(&mut self) {
        if self.is_recording() {
            return;
        }
        self.stop_mic_test();
        let source = self
            .input_devices
            .get(self.selected_input_index)
            .map(|(_, id)| id.clone())
            .unwrap_or_default();
        let test = MicTest {
            flag: Arc::new(AtomicBool::new(true)),
            audio: Arc::new(Mutex::new(Vec::new())),
            wave: Arc::new(Mutex::new(Vec::new())),
            error: Arc::new(Mutex::new(None)),
            started: Instant::now(),
            heard: false,
        };
        // Detached: the thread ends on its own when the flag goes down.
        drop(spawn_system_audio_recorder(
            test.flag.clone(),
            Arc::new(AtomicBool::new(false)),
            test.audio.clone(),
            test.wave.clone(),
            source,
            None,
            Some(test.error.clone()),
        ));
        self.mic_test = Some(test);
    }

    pub(super) fn stop_mic_test(&mut self) {
        if let Some(test) = self.mic_test.take() {
            test.flag.store(false, Ordering::SeqCst);
        }
    }

    /// Full-window assistant (the sidebar is hidden while it is open).
    pub(super) fn show_onboarding(&mut self, ctx: &egui::Context) {
        let Some(step) = self.onboarding else {
            return;
        };
        if step != OnboardingStep::Sound {
            self.stop_mic_test();
        }
        let p = Palette::for_theme(self.current_theme());
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(SPACE_24, SPACE_16)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_source("onboarding_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(SPACE_24);
                            let width = ONBOARDING_WIDTH.min(ui.available_width());
                            ui.set_max_width(width);
                            components::card_frame(ui).show(ui, |ui| {
                                ui.set_width(width - SPACE_16 * 2.0);
                                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                    self.onboarding_card(ui, step);
                                });
                            });
                            ui.add_space(SPACE_24);
                        });
                    });
            });
    }

    fn onboarding_card(&mut self, ui: &mut egui::Ui, step: OnboardingStep) {
        step_indicator(ui, step);
        ui.add_space(SPACE_16);
        match step {
            OnboardingStep::Welcome => self.welcome_step(ui),
            OnboardingStep::Sound => self.sound_step(ui),
            OnboardingStep::Transcription => self.transcription_step(ui),
            OnboardingStep::Ai => self.ai_step(ui),
        }
        ui.add_space(SPACE_24);
        ui.separator();
        ui.add_space(SPACE_12);
        self.onboarding_footer(ui, step);
    }

    fn onboarding_footer(&mut self, ui: &mut egui::Ui, step: OnboardingStep) {
        let mut go_to = None;
        let mut finish = false;
        ui.horizontal(|ui| {
            if ui
                .add(
                    ActionButton::new(ButtonKind::Ghost, "Omitir")
                        .tooltip("Puedes volver a este asistente desde «Estado y ayuda»"),
                )
                .clicked()
            {
                finish = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (label, icon) = match step {
                    OnboardingStep::Welcome => ("Empezar", icons::ARROW_RIGHT),
                    OnboardingStep::Ai => ("Terminar", icons::CHECK),
                    _ => ("Siguiente", icons::ARROW_RIGHT),
                };
                // One primary action per view: the permission guide's button wins.
                let kind = if step == OnboardingStep::Sound && self.needs_permission_guide() {
                    ButtonKind::Secondary
                } else {
                    ButtonKind::Primary
                };
                if ui.add(ActionButton::new(kind, label).icon(icon)).clicked() {
                    match step.next() {
                        Some(next) => go_to = Some(next),
                        None => finish = true,
                    }
                }
                if let Some(previous) = step.previous() {
                    if components::secondary_button(ui, Some(icons::ARROW_LEFT), "Atrás").clicked()
                    {
                        go_to = Some(previous);
                    }
                }
            });
        });
        if finish {
            self.finish_onboarding(ui.ctx());
        } else if let Some(step) = go_to {
            self.onboarding = Some(step);
        }
    }

    fn welcome_step(&mut self, ui: &mut egui::Ui) {
        if let Some(logo) = self.sidebar_logo(ui.ctx()) {
            ui.add(egui::Image::new(&logo).fit_to_exact_size(egui::vec2(LOGO_SIZE, LOGO_SIZE)));
            ui.add_space(SPACE_8);
        }
        ui.label(title("Te damos la bienvenida a Scrivano"));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                "Graba tus reuniones, clases o notas de voz y conviértelas en texto.",
            ))
            .wrap(true),
        );
        ui.add_space(SPACE_16);
        let p = palette(ui);
        for (glyph, text) in [
            (
                icons::LOCK_KEY,
                "Todo ocurre en tu equipo: tus grabaciones no se envían a internet.",
            ),
            (
                icons::FILE_TEXT,
                "La voz se convierte en texto automáticamente, sin conexión.",
            ),
            (
                icons::SPARKLE,
                "Si quieres, crea resúmenes con IA local (opcional).",
            ),
        ] {
            let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action);
            let mut job = components::icon_text_job(glyph, text, &style);
            job.wrap.max_width = ui.available_width();
            ui.add(egui::Label::new(job).wrap(true));
            ui.add_space(SPACE_8);
        }
        ui.add_space(SPACE_8);
        components::callout(
            ui,
            NoticeKind::Info,
            "Antes de grabar, avisa a las personas de la reunión y pide su permiso.",
        );
        ui.add_space(SPACE_12);
        ui.label(meta(
            ui,
            "Te llevará un minuto. Puedes omitirlo y volver cuando quieras.",
        ));
    }

    fn sound_step(&mut self, ui: &mut egui::Ui) {
        ui.label(title("Permisos y sonido"));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                "Comprobamos que Scrivano puede oír tu micrófono y el sonido del equipo.",
            ))
            .wrap(true),
        );
        ui.add_space(SPACE_16);
        if self.needs_permission_guide() {
            self.permission_guide(ui);
            ui.add_space(SPACE_16);
        }
        self.onboarding_checks(ui, &[CheckGroup::Permissions, CheckGroup::Sound]);
        ui.add_space(SPACE_16);

        components::field_label_help(
            ui,
            "Micrófono",
            "El micrófono que recoge tu voz. Si usas auriculares con micrófono, elígelos aquí.",
        );
        let before = self.selected_input_index;
        device_combo(
            ui,
            "onboarding_input",
            &self.input_devices,
            &mut self.selected_input_index,
        );
        if before != self.selected_input_index && self.mic_test.is_some() {
            self.start_mic_test();
        }
        ui.add_space(SPACE_12);
        components::field_label_help(
            ui,
            "Salida de sonido",
            "Los altavoces o auriculares por los que escuchas. Si no hay micrófono, Scrivano \
             graba lo que suena por aquí.",
        );
        device_combo(
            ui,
            "onboarding_output",
            &self.output_devices,
            &mut self.selected_output_index,
        );
        ui.add_space(SPACE_16);
        self.mic_test_panel(ui);
    }

    fn mic_test_panel(&mut self, ui: &mut egui::Ui) {
        let recording = self.is_recording();
        let active = self.mic_test.is_some();
        ui.horizontal(|ui| {
            let (label, icon) = if active {
                ("Detener prueba", icons::STOP)
            } else {
                ("Probar micrófono", icons::MICROPHONE)
            };
            if ui
                .add(
                    ActionButton::new(ButtonKind::Secondary, label)
                        .icon(icon)
                        .enabled(!recording)
                        .tooltip("Habla durante unos segundos para ver si llega el sonido"),
                )
                .clicked()
            {
                if active {
                    self.stop_mic_test();
                } else {
                    self.start_mic_test();
                }
            }
            components::help_tip(
                ui,
                "La barra se mueve cuando el micrófono recoge sonido. No se guarda nada.",
            );
        });

        let Some(test) = self.mic_test.as_mut() else {
            return;
        };
        let failed = test.error.lock().ok().and_then(|e| *e).is_some();
        let level = test
            .wave
            .lock()
            .map(|w| level_meter_percent(&w))
            .unwrap_or(0);
        if let Ok(mut audio) = test.audio.lock() {
            // Only the live level matters; nothing is kept.
            audio.clear();
        }
        test.heard |= level >= MIC_HEARD_LEVEL;
        let heard = test.heard;
        let expired = test.started.elapsed() >= MIC_TEST_DURATION;

        ui.add_space(SPACE_8);
        if failed {
            components::callout(
                ui,
                NoticeKind::Error,
                "No se pudo usar el micrófono. Revisa los permisos de arriba o elige otro \
                 micrófono.",
            );
            self.stop_mic_test();
            return;
        }
        let p = palette(ui);
        components::level_meter(ui, level, p.track_mic, "Nivel del micrófono");
        ui.add_space(SPACE_4);
        if heard {
            components::icon_text(
                ui,
                icons::CHECK_CIRCLE,
                "¡Se te oye bien!",
                IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action),
            );
        } else {
            ui.label(meta(ui, "Habla con normalidad: la barra debería moverse."));
        }
        if expired {
            self.stop_mic_test();
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
    }

    fn transcription_step(&mut self, ui: &mut egui::Ui) {
        ui.label(title("Transcripción"));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                "Scrivano convierte la voz en texto en tu equipo, sin internet.",
            ))
            .wrap(true),
        );
        ui.add_space(SPACE_16);
        self.onboarding_checks(ui, &[CheckGroup::Transcription, CheckGroup::Storage]);
        ui.add_space(SPACE_16);
        components::field_label_help(
            ui,
            "Idioma de tus grabaciones",
            "El idioma en el que se habla. Elegirlo bien mejora mucho el texto.",
        );
        let mut language = if self.settings.language_default == "en" {
            "en"
        } else {
            "es"
        };
        if components::segmented(ui, &mut language, &[("es", "Español"), ("en", "Inglés")]) {
            self.settings.language_default = language.to_string();
        }
    }

    fn ai_step(&mut self, ui: &mut egui::Ui) {
        ui.label(title("IA opcional"));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                "Con Ollama, Scrivano puede mejorar el texto y crear resúmenes, también sin \
                 salir de tu equipo. No hace falta para grabar ni para transcribir.",
            ))
            .wrap(true),
        );
        ui.add_space(SPACE_16);
        self.onboarding_checks(ui, &[CheckGroup::Ai]);
        if self.ollama_available {
            ui.add_space(SPACE_8);
            components::checkbox(
                ui,
                &mut self.ollama_enabled,
                body("Mejorar el texto automáticamente al terminar de grabar"),
            );
        }
        ui.add_space(SPACE_16);
        let p = palette(ui);
        components::icon_text(
            ui,
            icons::CHECK_CIRCLE,
            "Todo listo. Pulsa «Terminar» para empezar a grabar.",
            IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action),
        );
    }

    /// Check rows of `groups` with their fixes, plus "Comprobar de nuevo".
    fn onboarding_checks(&mut self, ui: &mut egui::Ui, groups: &[CheckGroup]) {
        let mut fix = None;
        match self.health.report.clone() {
            None => {
                ui.label(meta(ui, "Comprobando tu equipo…"));
            }
            Some(report) => {
                for group in groups {
                    for check in report.group(*group) {
                        // Permissions are handled by the guide above; devices are chosen
                        // right here, and settings stay closed while the assistant is open.
                        let allow = |f: FixAction| {
                            !matches!(
                                f,
                                FixAction::OpenPermissions
                                    | FixAction::ChooseDevices
                                    | FixAction::ChangeRecordingsFolder
                            )
                        };
                        // Granted permissions are not worth a row here ("Estado y ayuda"
                        // lists them all).
                        let granted_permission = check.group == CheckGroup::Permissions
                            && check.status == CheckStatus::Ok;
                        if check.id == CheckId::NotSnap || granted_permission {
                            continue;
                        }
                        if let Some(f) = check_row(ui, check, allow) {
                            fix = Some(f);
                        }
                        ui.add_space(SPACE_8);
                    }
                }
            }
        }
        self.recheck_button(ui);
        if let Some(fix) = fix {
            self.apply_fix(fix, ui.ctx());
        }
    }
}

/// "Paso 2 de 4" with one segment per step (the current one filled).
fn step_indicator(ui: &mut egui::Ui, step: OnboardingStep) {
    let p = palette(ui);
    let total = OnboardingStep::ALL.len();
    ui.label(meta(ui, format!("Paso {} de {}", step.index() + 1, total)));
    ui.add_space(SPACE_4);
    let width = ui.available_width();
    let gap = SPACE_4;
    let segment = (width - gap * (total as f32 - 1.0)) / total as f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, SPACE_4), egui::Sense::hover());
    for i in 0..total {
        let x = rect.left() + i as f32 * (segment + gap);
        let r = Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(segment, SPACE_4));
        let color = if i <= step.index() {
            p.action
        } else {
            p.border
        };
        ui.painter().rect_filled(r, SPACE_4 / 2.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::OnboardingStep;

    #[test]
    fn steps_go_forward_and_back_within_bounds() {
        assert_eq!(OnboardingStep::Welcome.previous(), None);
        assert_eq!(OnboardingStep::Welcome.next(), Some(OnboardingStep::Sound));
        assert_eq!(
            OnboardingStep::Ai.previous(),
            Some(OnboardingStep::Transcription)
        );
        assert_eq!(OnboardingStep::Ai.next(), None);
    }
}
