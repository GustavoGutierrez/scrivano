//! Terms of Use acceptance (clickwrap) and the responsible-use notice: the block of the
//! first-run assistant, the one-time screen for people who set Scrivano up before the
//! terms were shown (or accepted an older version), and the shared pieces used in
//! Ajustes (browser integration and "Acerca de"). See [`crate::terms`].

use eframe::egui::{self, Align, Layout};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, NoticeKind};
use super::theme::*;
use super::App;

/// "Términos de uso" and "Política de privacidad" links (open in the browser).
pub(super) fn legal_links(ui: &mut egui::Ui) {
    let lang = crate::i18n::lang();
    ui.horizontal_wrapped(|ui| {
        if components::ghost_button(
            ui,
            Some(icons::ARROW_SQUARE_OUT),
            tr!(es: "Términos de uso", en: "Terms of Use"),
        )
        .on_hover_text(tr!(es: "Se abre en el navegador", en: "Opens in your browser"))
        .clicked()
        {
            crate::system_open::open_url_in_background(&crate::terms::terms_url(lang));
        }
        if components::ghost_button(
            ui,
            Some(icons::ARROW_SQUARE_OUT),
            tr!(es: "Política de privacidad", en: "Privacy Policy"),
        )
        .on_hover_text(tr!(es: "Se abre en el navegador", en: "Opens in your browser"))
        .clicked()
        {
            crate::system_open::open_url_in_background(&crate::terms::privacy_url(lang));
        }
    });
}

/// The responsible-use text as a callout (body size, palette contrast).
pub(super) fn responsibility_callout(ui: &mut egui::Ui) {
    components::callout(ui, NoticeKind::Info, crate::terms::responsibility_text());
}

impl App {
    /// The current Terms of Use were accepted: recordings may start.
    pub(super) fn terms_accepted(&self) -> bool {
        crate::terms::may_record(self.settings.terms_version.as_deref())
    }

    /// Stores the acceptance of the current terms and lets the bridge start recordings.
    pub(super) fn accept_terms(&mut self) {
        let (version, at) = crate::terms::acceptance_now();
        self.settings.terms_version = Some(version);
        self.settings.terms_accepted_at = Some(at);
        self.save_settings();
        self.sync_bridge_settings();
    }

    /// Responsibility text, links and the required checkbox (assistant and the one-time
    /// screen). Returns whether the box is ticked (or the terms were already accepted).
    pub(super) fn terms_block(&mut self, ui: &mut egui::Ui) -> bool {
        responsibility_callout(ui);
        ui.add_space(SPACE_8);
        legal_links(ui);
        ui.add_space(SPACE_8);
        if self.terms_accepted() {
            if let Some(label) = crate::terms::accepted_label(
                self.settings.terms_version.as_deref(),
                self.settings.terms_accepted_at.as_deref(),
            ) {
                components::icon_text(
                    ui,
                    icons::CHECK_CIRCLE,
                    &label,
                    components::IconTextStyle::body(palette(ui).text),
                );
            }
            return true;
        }
        let width = ui.available_width();
        ui.scope(|ui| {
            ui.set_max_width(width);
            components::checkbox(
                ui,
                &mut self.terms_checked,
                egui::WidgetText::from(crate::terms::acceptance_label()),
            );
        });
        self.terms_checked
    }

    /// One-time, full-window screen for people who already set Scrivano up: nothing can
    /// be recorded until they accept the current terms. It has a single way forward and
    /// no close button, but nothing else in the app changes.
    pub(super) fn show_terms_screen(&mut self, ctx: &egui::Context) {
        let p = Palette::for_theme(self.current_theme());
        let mut accept = false;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(SPACE_24, SPACE_16)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .drag_to_scroll(false)
                    .id_source("terms_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(SPACE_24);
                            let width = ONBOARDING_WIDTH.min(ui.available_width());
                            ui.set_max_width(width);
                            components::card_frame(ui).show(ui, |ui| {
                                ui.set_width(width - SPACE_16 * 2.0);
                                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                    ui.label(title(tr!(
                                        es: "Términos de uso",
                                        en: "Terms of Use"
                                    )));
                                    ui.add_space(SPACE_4);
                                    ui.add(
                                        egui::Label::new(body_secondary(
                                            ui,
                                            tr!(
                                                es: "Antes de seguir grabando con Scrivano, lee \
                                                     y acepta los Términos de uso. Solo se pide \
                                                     una vez por versión.",
                                                en: "Before you keep recording with Scrivano, \
                                                     please read and accept the Terms of Use. \
                                                     We only ask once per version."
                                            ),
                                        ))
                                        .wrap(true),
                                    );
                                    ui.add_space(SPACE_16);
                                    let checked = self.terms_block(ui);
                                    ui.add_space(SPACE_16);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        accept = ui
                                            .add(
                                                ActionButton::new(
                                                    ButtonKind::Primary,
                                                    tr!(
                                                        es: "Aceptar y continuar",
                                                        en: "Accept and continue"
                                                    ),
                                                )
                                                .icon(icons::CHECK)
                                                .enabled(checked)
                                                .tooltip(if checked {
                                                    tr!(
                                                        es: "Guardar tu aceptación",
                                                        en: "Save your acceptance"
                                                    )
                                                } else {
                                                    tr!(
                                                        es: "Marca la casilla para continuar",
                                                        en: "Tick the box to continue"
                                                    )
                                                }),
                                            )
                                            .clicked();
                                    });
                                });
                            });
                            ui.add_space(SPACE_24);
                        });
                    });
            });
        if accept {
            self.accept_terms();
        }
    }
}
