//! Window policy while recording (see `crate::window_policy`): requests to show the
//! window (tray, second launch), closing to the background, "Finalizar y salir" and the
//! dialog shown when the window is closed during a recording.

use eframe::egui::{self, Align, Key, Layout, ViewportCommand};
use egui_phosphor::regular as icons;

use super::components;
use super::theme::*;
use super::App;
use crate::window_policy::{
    background, exit_step, must_reveal, on_close_request, Background, CloseRequest, ExitStep,
};

impl App {
    /// Runs every frame before anything is drawn.
    pub(super) fn apply_window_policy(&mut self, ctx: &egui::Context) {
        let snapshot = self.hub.snapshot();
        if self.hub.take_show() {
            self.reveal_window(ctx);
        } else if must_reveal(self.window_hidden, snapshot.tray_verified) {
            self.reveal_window(ctx);
            self.show_info(tr!(
                es: "El icono de Scrivano ya no aparece en la bandeja del sistema, así que la \
                 ventana vuelve a mostrarse.",
                en: "The Scrivano icon is no longer in the system tray, so the window is \
                 shown again.",
            ));
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            match on_close_request(self.is_recording(), snapshot.phase) {
                CloseRequest::Close => {}
                CloseRequest::Ask => {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    self.close_dialog = true;
                }
                CloseRequest::WaitForSave => {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    self.exit_after_save = true;
                    self.show_info(tr!(
                        es: "Scrivano se cerrará en cuanto termine de guardar el audio.",
                        en: "Scrivano will close as soon as it finishes saving the audio.",
                    ));
                }
            }
        }

        if self.exit_after_save {
            match exit_step(self.is_recording(), snapshot.phase) {
                ExitStep::Wait => {}
                ExitStep::Exit => {
                    self.exit_after_save = false;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                ExitStep::Abort => {
                    self.exit_after_save = false;
                    self.reveal_window(ctx);
                }
            }
        }
    }

    /// Restores, unminimizes and focuses the window ("Abrir Scrivano").
    pub(super) fn reveal_window(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.window_hidden = false;
        self.hub.set_window_hidden(false);
    }

    /// Keeps recording without the window: hidden with a verified tray, else minimized.
    fn send_to_background(&mut self, ctx: &egui::Context) {
        match background(self.hub.snapshot().tray_verified) {
            Background::Hide => {
                // Tell the tray first so its icon never disappears with the window.
                self.hub.set_window_hidden(true);
                self.window_hidden = true;
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
            Background::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
        }
    }

    /// "La grabación sigue en curso": keep recording in the background, finish and quit,
    /// or cancel (Escape).
    pub(super) fn show_close_dialog(&mut self, ctx: &egui::Context) {
        if !self.close_dialog {
            return;
        }
        if !self.is_recording() {
            self.close_dialog = false;
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.close_dialog = false;
            return;
        }
        let tray = self.hub.snapshot().tray_verified;
        let (where_text, keep_label, keep_icon) = if tray {
            (
                tr!(
                    es: "Scrivano se oculta y sigue en el icono de la bandeja del sistema, \
                     desde donde \
                     puedes pausar, añadir marcadores o finalizar.",
                    en: "Scrivano hides and stays in the system tray icon, where you can pause, \
                     add markers or finish.",
                ),
                tr!(es: "Ocultar y seguir grabando", en: "Hide and keep recording"),
                icons::EYE_SLASH,
            )
        } else {
            (
                tr!(
                    es: "Scrivano se minimiza y sigue disponible en la barra de tareas.",
                    en: "Scrivano minimizes and stays available in the taskbar.",
                ),
                tr!(es: "Minimizar y seguir grabando", en: "Minimize and keep recording"),
                icons::ARROW_DOWN,
            )
        };
        let mut keep = false;
        let mut finish = false;
        let mut cancel = false;
        egui::Window::new(tr!(
            es: "La grabación sigue en curso",
            en: "The recording is still running",
        ))
        .id(egui::Id::new("close_while_recording"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            // A fixed width keeps the right-aligned actions inside the dialog.
            ui.set_width(DIALOG_WIDTH);
            ui.label(
                body(tr!(
                    es: "Cerrar la ventana no detiene la grabación.",
                    en: "Closing the window doesn't stop the recording.",
                ))
                .strong(),
            );
            ui.add_space(SPACE_8);
            ui.label(body(where_text));
            ui.add_space(SPACE_8);
            ui.label(meta(
                ui,
                tr!(
                    es: "«Finalizar y salir» guarda el audio y después cierra Scrivano. La \
                     transcripción de esta grabación no se hará ahora.",
                    en: "\"Finish and quit\" saves the audio and then closes Scrivano. This \
                     recording won't be transcribed now.",
                ),
            ));
            ui.add_space(SPACE_16);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if components::primary_button(ui, Some(keep_icon), keep_label).clicked() {
                        keep = true;
                    }
                    if components::secondary_button(
                        ui,
                        Some(icons::STOP),
                        tr!(es: "Finalizar y salir", en: "Finish and quit"),
                    )
                    .clicked()
                    {
                        finish = true;
                    }
                    if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel"))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        });
        if keep {
            self.close_dialog = false;
            self.send_to_background(ctx);
        } else if finish {
            self.close_dialog = false;
            self.exit_after_save = true;
            self.finish_capture(ctx);
        } else if cancel {
            self.close_dialog = false;
        }
    }
}
