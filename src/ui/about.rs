//! "Acerca de" card, shown at the end of Settings → Sistema.

use eframe::egui;
use egui_phosphor::regular as icons;

use super::components;
use super::theme::*;

/// Version, short description, main features, technology and author.
pub(super) fn render_about_card(ui: &mut egui::Ui) {
    components::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        components::card_title(ui, icons::INFO, "Acerca de");
        ui.horizontal(|ui| {
            ui.label(section("Scrivano"));
            let p = palette(ui);
            components::status_badge(
                ui,
                &format!("Versión {}", env!("CARGO_PKG_VERSION")),
                p.action,
            );
        });
        ui.label(body_secondary(
            ui,
            "Graba y transcribe tus reuniones en tu equipo. Todo funciona sin conexión.",
        ));
        ui.add_space(SPACE_12);

        for (glyph, heading, description) in [
            (
                icons::MICROPHONE,
                "Captura de audio",
                "Graba el micrófono o lo que suena en tu equipo (PulseAudio / PipeWire).",
            ),
            (
                icons::FILE_TEXT,
                "Transcripción local",
                "Whisper convierte la voz en texto; tus datos no salen de tu equipo.",
            ),
            (
                icons::SPARKLE,
                "IA local opcional",
                "Ollama corrige el texto y crea resúmenes con modelos instalados en tu equipo.",
            ),
            (
                icons::FOLDER,
                "Biblioteca",
                "Busca, organiza y exporta tus grabaciones con su audio, texto y resúmenes.",
            ),
        ] {
            ui.horizontal(|ui| {
                ui.label(icon(glyph).color(palette(ui).text_secondary));
                ui.vertical(|ui| {
                    ui.label(body(heading).strong());
                    ui.label(meta(ui, description));
                });
            });
            ui.add_space(SPACE_4);
        }

        ui.add_space(SPACE_8);
        ui.horizontal_wrapped(|ui| {
            for label in [
                "Rust",
                "egui 0.27",
                "whisper-rs",
                "PulseAudio",
                "Ollama",
                "SQLite",
            ] {
                components::tech_badge(ui, label);
            }
        });
        ui.add_space(SPACE_12);
        ui.label(meta(
            ui,
            "Desarrollado por Gustavo Gutiérrez · Bogotá, Colombia",
        ));
    });
}
