//! First-run assistant: five short steps in a centered card (welcome, permissions and
//! sound, transcription, the speech model download, optional AI). "Omitir" is always available and it never blocks
//! recording. It reopens from "Estado y ayuda" and Ajustes → Sistema.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Layout, Rect, Vec2};
use egui_phosphor::regular as icons;

use super::capture::Metered;
use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::health::{check_row, checking_computer_label};
use super::settings::device_combo;
use super::theme::*;
use super::App;
use crate::capture::engine::{OpenState, TrackRequest};
use crate::capture::TrackKind;
use crate::health::{CheckGroup, CheckId, CheckStatus, FixAction};
use crate::settings_store::AiProvider;

/// The microphone test stops by itself after this long.
const MIC_TEST_DURATION: Duration = Duration::from_secs(20);

/// Level (0–100) above which the test says "we hear you".
const MIC_HEARD_LEVEL: i32 = 35;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnboardingStep {
    Welcome,
    Sound,
    Transcription,
    Model,
    Ai,
}

impl OnboardingStep {
    const ALL: [OnboardingStep; 5] = [
        OnboardingStep::Welcome,
        OnboardingStep::Sound,
        OnboardingStep::Transcription,
        OnboardingStep::Model,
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

/// A short levels-only capture of the chosen microphone (nothing is kept).
pub(super) struct MicTest {
    metered: Metered,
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
            self.show_error(tr!(
                es: "No se pudieron guardar los ajustes del asistente.",
                en: "The assistant's settings could not be saved."
            ));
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
        let Some((source, name)) = self.mic_source() else {
            return;
        };
        let request = TrackRequest {
            track: TrackKind::Mic,
            source,
        };
        self.mic_test = Some(MicTest {
            metered: Metered::open_levels(vec![(request, name)]),
            started: Instant::now(),
            heard: false,
        });
    }

    pub(super) fn stop_mic_test(&mut self) {
        // Dropping the engine stops and joins its threads.
        self.mic_test = None;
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
                    .drag_to_scroll(false)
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
            OnboardingStep::Model => {
                self.onboarding_model_ready = self.model_step(ui);
            }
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
        // Nothing moves on from the first step until the Terms of Use are accepted.
        let terms_ready =
            step != OnboardingStep::Welcome || self.terms_accepted() || self.terms_checked;
        let terms_tip = tr!(
            es: "Acepta los Términos de uso para continuar",
            en: "Accept the Terms of Use to continue"
        );
        ui.horizontal(|ui| {
            if ui
                .add(
                    ActionButton::new(ButtonKind::Ghost, tr!(es: "Omitir", en: "Skip"))
                        .enabled(terms_ready)
                        .tooltip(if terms_ready {
                            tr!(
                                es: "Puedes volver a este asistente desde «Estado y ayuda»",
                                en: "You can come back to this assistant from \"Status & help\""
                            )
                        } else {
                            terms_tip
                        }),
                )
                .clicked()
            {
                finish = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Without a model the download is the main action and this one says the
                // step can wait.
                let model_pending = step == OnboardingStep::Model && !self.onboarding_model_ready;
                let (label, icon) = match step {
                    OnboardingStep::Welcome => {
                        (tr!(es: "Empezar", en: "Start"), icons::ARROW_RIGHT)
                    }
                    OnboardingStep::Ai => (tr!(es: "Terminar", en: "Finish"), icons::CHECK),
                    _ if model_pending => (tr!(es: "Más tarde", en: "Later"), icons::ARROW_RIGHT),
                    _ => (tr!(es: "Siguiente", en: "Next"), icons::ARROW_RIGHT),
                };
                // One primary action per view: the permission guide's or the download's
                // button wins.
                let kind = if (step == OnboardingStep::Sound && self.needs_permission_guide())
                    || model_pending
                {
                    ButtonKind::Secondary
                } else {
                    ButtonKind::Primary
                };
                let primary = ActionButton::new(kind, label)
                    .icon(icon)
                    .enabled(terms_ready);
                let primary = if terms_ready {
                    primary
                } else {
                    primary.tooltip(terms_tip)
                };
                if ui.add(primary).clicked() {
                    match step.next() {
                        Some(next) => go_to = Some(next),
                        None => finish = true,
                    }
                }
                if let Some(previous) = step.previous() {
                    if components::secondary_button(
                        ui,
                        Some(icons::ARROW_LEFT),
                        tr!(es: "Atrás", en: "Back"),
                    )
                    .clicked()
                    {
                        go_to = Some(previous);
                    }
                }
            });
        });
        if (finish || go_to.is_some()) && !self.terms_accepted() && self.terms_checked {
            self.accept_terms();
        }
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
        ui.label(title(tr!(
            es: "Te damos la bienvenida a Scrivano",
            en: "Welcome to Scrivano"
        )));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                tr!(
                    es: "Graba tus reuniones, clases o notas de voz y conviértelas en texto.",
                    en: "Record your meetings, classes or voice notes and turn them into text."
                ),
            ))
            .wrap(true),
        );
        ui.add_space(SPACE_16);
        let p = palette(ui);
        for (glyph, text) in [
            (
                icons::LOCK_KEY,
                tr!(
                    es: "Todo ocurre en tu equipo: tus grabaciones no se envían a internet.",
                    en: "Everything happens on your computer: your recordings are not sent \
                         to the internet."
                ),
            ),
            (
                icons::FILE_TEXT,
                tr!(
                    es: "La voz se convierte en texto automáticamente, sin conexión.",
                    en: "Speech is turned into text automatically, offline."
                ),
            ),
            (
                icons::SPARKLE,
                tr!(
                    es: "Si quieres, crea resúmenes con IA local (opcional).",
                    en: "If you like, write summaries with local AI (optional)."
                ),
            ),
        ] {
            let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action);
            let mut job = components::icon_text_job(glyph, text, &style);
            job.wrap.max_width = ui.available_width();
            ui.add(egui::Label::new(job).wrap(true));
            ui.add_space(SPACE_8);
        }
        ui.add_space(SPACE_8);
        // Clickwrap: the Terms of Use must be accepted before leaving this step.
        self.terms_block(ui);
        ui.add_space(SPACE_12);
        ui.label(meta(
            ui,
            tr!(
                es: "Te llevará un minuto. Puedes omitirlo y volver cuando quieras.",
                en: "It takes a minute. You can skip it and come back any time."
            ),
        ));
    }

    fn sound_step(&mut self, ui: &mut egui::Ui) {
        ui.label(title(
            tr!(es: "Permisos y sonido", en: "Permissions and sound"),
        ));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                tr!(
                    es: "Comprobamos que Scrivano puede oír tu micrófono y el sonido del equipo.",
                    en: "We check that Scrivano can hear your microphone and this computer's \
                         sound."
                ),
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
            tr!(es: "Micrófono", en: "Microphone"),
            tr!(
                es: "El micrófono que recoge tu voz. Si usas auriculares con micrófono, elígelos \
                     aquí.",
                en: "The microphone that picks up your voice. If you use a headset, choose it \
                     here."
            ),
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
            tr!(es: "Salida de sonido", en: "Sound output"),
            tr!(
                es: "Los altavoces o auriculares por los que escuchas. Si no hay micrófono, \
                     Scrivano graba lo que suena por aquí.",
                en: "The speakers or headphones you listen with. Without a microphone, \
                     Scrivano records what plays here."
            ),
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
                (tr!(es: "Detener prueba", en: "Stop test"), icons::STOP)
            } else {
                (
                    tr!(es: "Probar micrófono", en: "Test microphone"),
                    icons::MICROPHONE,
                )
            };
            if ui
                .add(
                    ActionButton::new(ButtonKind::Secondary, label)
                        .icon(icon)
                        .enabled(!recording)
                        .tooltip(tr!(
                            es: "Habla durante unos segundos para ver si llega el sonido",
                            en: "Speak for a few seconds to see if the sound comes through"
                        )),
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
                tr!(
                    es: "La barra se mueve cuando el micrófono recoge sonido. No se guarda nada.",
                    en: "The bar moves when the microphone picks up sound. Nothing is saved."
                ),
            );
        });

        let Some(test) = self.mic_test.as_mut() else {
            return;
        };
        let state = test.metered.engine.open_state();
        if state == OpenState::Ready && !test.metered.engine.is_started() {
            test.metered.engine.start();
        }
        test.metered
            .watch(crate::capture::analysis::ViewNeeds::NONE);
        test.metered.pump();
        let failed = matches!(state, OpenState::Blocked(_));
        let level = test.metered.meter_percent(TrackKind::Mic);
        test.heard |= level >= MIC_HEARD_LEVEL;
        let heard = test.heard;
        let expired = test.started.elapsed() >= MIC_TEST_DURATION;

        ui.add_space(SPACE_8);
        if failed {
            components::callout(
                ui,
                NoticeKind::Error,
                tr!(
                    es: "No se pudo usar el micrófono. Revisa los permisos de arriba o elige otro \
                         micrófono.",
                    en: "The microphone could not be used. Check the permissions above or \
                         choose another microphone."
                ),
            );
            self.stop_mic_test();
            return;
        }
        let p = palette(ui);
        components::level_meter(
            ui,
            level,
            p.track_mic,
            tr!(es: "Nivel del micrófono", en: "Microphone level"),
        );
        ui.add_space(SPACE_4);
        if heard {
            components::icon_text(
                ui,
                icons::CHECK_CIRCLE,
                tr!(es: "¡Se te oye bien!", en: "We can hear you well!"),
                IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action),
            );
        } else {
            ui.label(meta(
                ui,
                tr!(
                    es: "Habla con normalidad: la barra debería moverse.",
                    en: "Speak normally: the bar should move."
                ),
            ));
        }
        if expired {
            self.stop_mic_test();
        } else {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
    }

    fn transcription_step(&mut self, ui: &mut egui::Ui) {
        ui.label(title(tr!(es: "Transcripción", en: "Transcription")));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                tr!(
                    es: "Scrivano convierte la voz en texto en tu equipo, sin internet.",
                    en: "Scrivano turns speech into text on your computer, without internet."
                ),
            ))
            .wrap(true),
        );
        ui.add_space(SPACE_16);
        self.onboarding_checks(ui, &[CheckGroup::Transcription, CheckGroup::Storage]);
        ui.add_space(SPACE_16);
        components::field_label_help(
            ui,
            tr!(es: "Idioma de tus grabaciones", en: "Language of your recordings"),
            tr!(
                es: "El idioma en el que se habla. Elegirlo bien mejora mucho el texto.",
                en: "The language being spoken. Choosing it right greatly improves the text."
            ),
        );
        let mut language = if self.settings.language_default == "en" {
            "en"
        } else {
            "es"
        };
        let options = [
            ("es", tr!(es: "Español", en: "Spanish")),
            ("en", tr!(es: "Inglés", en: "English")),
        ];
        if components::segmented(ui, &mut language, &options) {
            self.settings.language_default = language.to_string();
        }
    }

    /// Downloads the speech model recommended for this machine. Returns whether a model
    /// is usable or on its way.
    fn model_step(&mut self, ui: &mut egui::Ui) -> bool {
        ui.label(title(tr!(
            es: "Modelo de transcripción",
            en: "Transcription model"
        )));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                tr!(
                    es: "Para pasar la voz a texto, Scrivano usa un modelo que se descarga una \
                         sola vez. Después funciona sin internet y nada sale de tu equipo.",
                    en: "To turn speech into text, Scrivano uses a model that is downloaded \
                         only once. After that it works offline and nothing leaves your \
                         computer."
                ),
            ))
            .wrap(true),
        );
        ui.add_space(SPACE_16);
        self.onboarding_model_block(ui)
    }

    fn ai_step(&mut self, ui: &mut egui::Ui) {
        ui.label(title(tr!(es: "IA opcional", en: "Optional AI")));
        ui.add_space(SPACE_4);
        ui.add(
            egui::Label::new(body_secondary(
                ui,
                tr!(
                    es: "La IA integrada crea resúmenes, tareas y decisiones sin salir de tu \
                         equipo. Su modelo se descarga una vez desde Ajustes → IA. No hace falta \
                         para grabar ni para transcribir.",
                    en: "The integrated AI writes summaries, tasks and decisions without \
                         leaving your computer. Its model is downloaded once from Settings > \
                         AI. It is not needed to record or transcribe."
                ),
            ))
            .wrap(true),
        );
        ui.add_space(SPACE_16);
        self.onboarding_checks(ui, &[CheckGroup::Ai]);
        if self.ollama_available && self.settings.ai_provider() == AiProvider::Ollama {
            ui.add_space(SPACE_8);
            components::checkbox(
                ui,
                &mut self.ollama_enabled,
                body(tr!(
                    es: "Mejorar el texto automáticamente al terminar de grabar",
                    en: "Improve the text automatically when a recording ends"
                )),
            );
        }
        ui.add_space(SPACE_16);
        let p = palette(ui);
        components::icon_text(
            ui,
            icons::CHECK_CIRCLE,
            tr!(
                es: "Todo listo. Pulsa «Terminar» para empezar a grabar.",
                en: "All set. Press \"Finish\" to start recording."
            ),
            IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action),
        );
    }

    /// Check rows of `groups` with their fixes, plus "Comprobar de nuevo".
    fn onboarding_checks(&mut self, ui: &mut egui::Ui, groups: &[CheckGroup]) {
        let mut fix = None;
        match self.health.report.clone() {
            None => {
                ui.label(meta(ui, checking_computer_label()));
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
                        // The download is the next step, not a missing model here.
                        if check.id == CheckId::Model && check.fix == Some(FixAction::DownloadModel)
                        {
                            components::callout(
                                ui,
                                NoticeKind::Info,
                                tr!(
                                    es: "Falta el modelo de transcripción: lo descargas en el \
                                         paso siguiente.",
                                    en: "The transcription model is missing: you download it \
                                         in the next step."
                                ),
                            );
                            ui.add_space(SPACE_8);
                            continue;
                        }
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
    let current = step.index() + 1;
    ui.label(meta(
        ui,
        trf!(es: "Paso {current} de {total}", en: "Step {current} of {total}"),
    ));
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
            OnboardingStep::Transcription.next(),
            Some(OnboardingStep::Model)
        );
        assert_eq!(OnboardingStep::Ai.previous(), Some(OnboardingStep::Model));
        assert_eq!(OnboardingStep::Ai.next(), None);
    }
}
