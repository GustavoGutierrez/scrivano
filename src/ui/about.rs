//! "Acerca de" card, shown at the end of Settings → Sistema.

use eframe::egui;
use egui_phosphor::regular as icons;

use super::components::{self, IconTextStyle};
use super::theme::*;

/// Version, short description, main features, technology, author, and the accepted
/// Terms of Use (`terms_accepted`: "Términos aceptados el …", `None` when not accepted).
pub(super) fn render_about_card(ui: &mut egui::Ui, terms_accepted: Option<&str>) {
    components::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        components::card_title(ui, icons::INFO, tr!(es: "Acerca de", en: "About"));
        ui.horizontal(|ui| {
            ui.label(section("Scrivano"));
            let p = palette(ui);
            components::status_badge(
                ui,
                &trf!(es: "Versión {}", en: "Version {}", env!("CARGO_PKG_VERSION")),
                p.action,
            );
        });
        ui.label(body_secondary(
            ui,
            tr!(
                es: "Graba y transcribe tus reuniones en tu equipo. Todo funciona sin conexión.",
                en: "Record and transcribe your meetings on your computer. Everything works offline."
            ),
        ));
        ui.add_space(SPACE_12);

        for (glyph, heading, description) in [
            (
                icons::MICROPHONE,
                tr!(es: "Captura de audio", en: "Audio capture"),
                tr!(
                    es: "Graba el micrófono o lo que suena en tu equipo (PulseAudio / PipeWire).",
                    en: "Records the microphone or what plays on your computer (PulseAudio / PipeWire)."
                ),
            ),
            (
                icons::FILE_TEXT,
                tr!(es: "Transcripción local", en: "Local transcription"),
                tr!(
                    es: "Whisper convierte la voz en texto; tus datos no salen de tu equipo.",
                    en: "Whisper turns speech into text; your data never leaves your computer."
                ),
            ),
            (
                icons::SPARKLE,
                tr!(es: "IA local opcional", en: "Optional local AI"),
                tr!(
                    es: "Ollama corrige el texto y crea resúmenes con modelos instalados en tu equipo.",
                    en: "Ollama fixes the text and writes summaries with models on your computer."
                ),
            ),
            (
                icons::FOLDER,
                tr!(es: "Biblioteca", en: "Library"),
                tr!(
                    es: "Busca, organiza y exporta tus grabaciones con su audio, texto y resúmenes.",
                    en: "Search, organize and export your recordings with their audio, text and summaries."
                ),
            ),
        ] {
            let style = IconTextStyle::body(ui.visuals().strong_text_color())
                .icon_color(palette(ui).text_secondary);
            components::icon_text(ui, glyph, heading, style);
            ui.horizontal(|ui| {
                // Description aligned under the heading text, past the icon.
                ui.add_space(ICON_SIZE + SPACE_8);
                ui.label(meta(ui, description));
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
            tr!(
                es: "Desarrollado por Gustavo Gutiérrez · Bogotá, Colombia",
                en: "Made by Gustavo Gutiérrez · Bogotá, Colombia"
            ),
        ));
        ui.add_space(SPACE_12);
        components::callout(
            ui,
            components::NoticeKind::Info,
            crate::terms::responsibility_text(),
        );
        ui.add_space(SPACE_8);
        let p = palette(ui);
        let status = terms_accepted.map(str::to_string).unwrap_or_else(|| {
            tr!(
                es: "Términos de uso sin aceptar",
                en: "Terms of Use not accepted yet"
            )
            .to_string()
        });
        components::icon_text(
            ui,
            icons::SEAL_CHECK,
            &status,
            IconTextStyle::meta(p.text_secondary),
        );
        super::terms::legal_links(ui);
    });
}
