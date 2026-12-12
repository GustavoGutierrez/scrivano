//! Detail view of the selected recording (central panel): header with actions, player,
//! summaries and transcript.

use eframe::egui::{self, FontFamily};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind};
use super::library::{
    favorite_button, RecordingAction, CATEGORY_MAX_CHARS, RECORDING_TITLE_MAX_CHARS,
};
use super::theme::*;
use super::{App, PHOSPHOR_FILL_FAMILY};
use crate::database::{RecordingEntry, Summary};
use crate::library_index::{display_title, long_date_label};
use crate::recording_filter::{category_options, same_category};

/// Summary templates offered in the detail view: (key, label, icon).
const SUMMARY_TEMPLATES: [(&str, &str, &str); 5] = [
    ("executive", "Ejecutivo", icons::FILE_TEXT),
    ("complete", "Completo", icons::ARTICLE),
    ("tasks", "Tareas", icons::CHECK_SQUARE),
    ("jira", "Jira", icons::KANBAN),
    ("decisions", "Decisiones", icons::GAVEL),
];

/// Transcript formats offered by "Exportar": (key, label).
const EXPORT_FORMATS: [(&str, &str); 5] = [
    ("txt", "Texto (.txt)"),
    ("md", "Markdown (.md)"),
    ("json", "Datos JSON (.json)"),
    ("srt", "Subtítulos SRT (.srt)"),
    ("vtt", "Subtítulos VTT (.vtt)"),
];

fn summary_label(template: &str) -> &str {
    SUMMARY_TEMPLATES
        .iter()
        .find(|(key, _, _)| *key == template)
        .map(|(_, label, _)| *label)
        .unwrap_or(template)
}

impl App {
    pub(super) fn show_detail(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let mut actions = Vec::new();
        egui::ScrollArea::vertical()
            .id_source(("detail_scroll", entry.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                self.detail_header(ui, entry, &mut actions);
                ui.add_space(SPACE_16);
                self.player_card(ui, entry);
                ui.add_space(SPACE_16);
                self.summaries_card(ui, entry);
                ui.add_space(SPACE_16);
                self.transcript_card(ui, entry);
                ui.add_space(SPACE_24);
            });
        for action in actions {
            self.apply_recording_action(action);
        }
    }

    fn detail_header(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        actions: &mut Vec<RecordingAction>,
    ) {
        if self.editing_recording_id == Some(entry.id) {
            self.rename_row(ui, entry, actions);
        } else {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.more_menu(ui, entry, actions);
                    self.export_menu(ui, entry);
                    ui.with_layout(
                        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                        |ui| {
                            ui.label(title(display_title(entry)));
                        },
                    );
                });
            });
        }

        ui.horizontal_wrapped(|ui| {
            let p = palette(ui);
            ui.label(icon(icons::CALENDAR_BLANK).color(p.text_secondary));
            ui.label(body_secondary(ui, long_date_label(&entry.created_at)));
            ui.label(body_secondary(ui, "·"));
            ui.label(icon(icons::CLOCK).color(p.text_secondary));
            ui.label(body_secondary(ui, entry.duration_display()));
            if entry.ollama_used {
                ui.label(body_secondary(ui, "·"));
                ui.label(icon(icons::SPARKLE).color(p.text_secondary));
                ui.label(body_secondary(ui, "Texto mejorado con IA local"));
            }
        });
        ui.add_space(SPACE_8);

        ui.horizontal_wrapped(|ui| {
            let fill_star = ui.fonts(|f| {
                f.families()
                    .contains(&FontFamily::Name(PHOSPHOR_FILL_FAMILY.into()))
            });
            if ui
                .add(favorite_button(entry.is_favorite, fill_star, palette(ui)))
                .clicked()
            {
                actions.push(RecordingAction::ToggleFavorite {
                    id: entry.id,
                    favorite: !entry.is_favorite,
                });
            }
            if ui
                .add(
                    ActionButton::new(ButtonKind::Ghost, "")
                        .icon(icons::PENCIL_SIMPLE)
                        .tooltip("Renombrar"),
                )
                .clicked()
            {
                actions.push(RecordingAction::StartRename {
                    id: entry.id,
                    current: display_title(entry).to_string(),
                });
            }
            self.category_menu(ui, entry, actions);
            if let Some(tags) = &entry.tags {
                for tag in tags
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .take(5)
                {
                    components::tech_badge(ui, tag);
                }
            }
        });
    }

    fn rename_row(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        actions: &mut Vec<RecordingAction>,
    ) {
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.rename_buffer)
                    .margin(egui::vec2(SPACE_8, SPACE_8))
                    .font(egui::FontId::proportional(FONT_SECTION))
                    .hint_text("Nombre de la grabación")
                    .char_limit(RECORDING_TITLE_MAX_CHARS)
                    .desired_width((ui.available_width() - MIN_TARGET * 6.0).max(MIN_TARGET * 4.0)),
            );
            if self.rename_focus_pending {
                field.request_focus();
                self.rename_focus_pending = false;
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let save = components::primary_button(ui, Some(icons::CHECK), "Guardar").clicked();
            let cancel = components::ghost_button(ui, None, "Cancelar").clicked();
            if escape || cancel {
                actions.push(RecordingAction::CancelRename);
            } else if enter || save {
                actions.push(RecordingAction::SaveRename { id: entry.id });
            }
        });
        ui.add_space(SPACE_8);
    }

    fn category_menu(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        actions: &mut Vec<RecordingAction>,
    ) {
        let current = entry.category.as_deref();
        let label = format!("Categoría: {}", current.unwrap_or("ninguna"));
        let choices = category_options(&self.recording_categories);
        components::menu_button(ui, icons::TAG, &label, "Asignar una categoría", |ui| {
            let check = |selected: bool| {
                if selected {
                    icons::CHECK
                } else {
                    icons::DOT_OUTLINE
                }
            };
            if components::menu_item(ui, check(current.is_none()), "Sin categoría").clicked() {
                actions.push(RecordingAction::SetCategory {
                    id: entry.id,
                    category: None,
                });
                ui.close_menu();
            }
            for option in &choices {
                let selected = current.is_some_and(|c| same_category(c, option));
                if components::menu_item(ui, check(selected), option).clicked() {
                    actions.push(RecordingAction::SetCategory {
                        id: entry.id,
                        category: Some(option.clone()),
                    });
                    ui.close_menu();
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.new_category_buffer)
                        .margin(egui::vec2(SPACE_8, SPACE_8))
                        .hint_text("Nueva categoría")
                        .char_limit(CATEGORY_MAX_CHARS)
                        .desired_width(MENU_WIDTH - MIN_TARGET - SPACE_16),
                );
                let has_text = !self.new_category_buffer.trim().is_empty();
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let add = ui
                    .add_enabled_ui(has_text, |ui| {
                        components::ghost_icon_button(ui, icons::PLUS, "Crear y asignar categoría")
                    })
                    .inner
                    .clicked();
                if has_text && (enter || add) {
                    actions.push(RecordingAction::SetCategory {
                        id: entry.id,
                        category: Some(self.new_category_buffer.trim().to_string()),
                    });
                    self.new_category_buffer.clear();
                    ui.close_menu();
                }
            });
        });
    }

    fn export_menu(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        components::menu_button(
            ui,
            icons::EXPORT,
            "Exportar",
            "Guardar la transcripción en otro formato",
            |ui| {
                ui.label(meta(ui, "Transcripción"));
                for (format, label) in EXPORT_FORMATS {
                    if components::menu_item(ui, icons::FILE_TEXT, label).clicked() {
                        self.export_recording_transcript(entry, format);
                        ui.close_menu();
                    }
                }
                ui.separator();
                ui.label(meta(ui, "Audio"));
                if components::menu_item(
                    ui,
                    icons::FOLDER_OPEN,
                    "Mostrar el audio (.wav) en su carpeta",
                )
                .clicked()
                {
                    self.export_recording_audio(entry, "wav");
                    ui.close_menu();
                }
            },
        );
    }

    fn more_menu(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        actions: &mut Vec<RecordingAction>,
    ) {
        components::menu_button(ui, icons::DOTS_THREE, "", "Más acciones", |ui| {
            if components::menu_item(ui, icons::FILE_TEXT, "Abrir la transcripción").clicked() {
                open_with_system(&entry.filepath);
                ui.close_menu();
            }
            if components::menu_item(ui, icons::FOLDER_OPEN, "Mostrar archivos en la carpeta")
                .clicked()
            {
                if let Some(parent) = std::path::Path::new(&entry.filepath).parent() {
                    open_with_system(&parent.to_string_lossy());
                }
                ui.close_menu();
            }
            ui.separator();
            if components::danger_menu_item(ui, icons::TRASH, "Eliminar grabación…").clicked() {
                actions.push(RecordingAction::RequestDelete(entry.id));
                ui.close_menu();
            }
        });
    }

    #[cfg(feature = "audio-playback")]
    fn player_card(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let wav_path = entry.filepath.replace(".txt", ".wav");
            if !std::path::Path::new(&wav_path).exists() {
                ui.horizontal(|ui| {
                    ui.label(icon(icons::WARNING).color(palette(ui).warning));
                    ui.label(body(
                        "Esta grabación no tiene archivo de audio para reproducir.",
                    ));
                });
                return;
            }

            let player = self.audio_player.as_ref();
            let is_playing = player.map(|p| p.is_playing()).unwrap_or(false);
            let is_paused = player.map(|p| p.is_paused()).unwrap_or(false);
            let is_current = self.current_playing_id == Some(entry.id);
            let total = entry.duration_secs;
            let elapsed = if is_current && (is_playing || is_paused) {
                crate::playback::clamp_elapsed(
                    player.map(|p| p.get_elapsed_secs()).unwrap_or(0.0),
                    total,
                )
            } else {
                0.0
            };

            ui.horizontal(|ui| {
                let (glyph, tooltip) = if is_current && is_playing {
                    (icons::PAUSE, "Pausar")
                } else {
                    (icons::PLAY, "Reproducir")
                };
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Primary, "")
                            .icon(glyph)
                            .tooltip(tooltip),
                    )
                    .clicked()
                {
                    self.toggle_playback(entry);
                }
                ui.add_enabled_ui(is_current && (is_playing || is_paused), |ui| {
                    if components::ghost_icon_button(ui, icons::STOP, "Detener").clicked() {
                        self.stop_playback();
                    }
                });
                ui.label(body(format!(
                    "{} / {}",
                    super::format_time_simple(elapsed),
                    super::format_time_simple(total)
                )));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let slider = ui.add_sized(
                        egui::vec2(VOLUME_SLIDER_WIDTH, MIN_TARGET),
                        egui::Slider::new(&mut self.playback_volume, 0.0..=1.0).show_value(false),
                    );
                    let _ = components::clickable(slider).on_hover_text("Volumen");
                    ui.label(icon(icons::SPEAKER_HIGH).color(palette(ui).text_secondary));
                    if let Some(player) = &self.audio_player {
                        player.set_volume(self.playback_volume);
                    }
                });
            });
        });
    }

    #[cfg(not(feature = "audio-playback"))]
    fn player_card(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let wav_path = entry.filepath.replace(".txt", ".wav");
            ui.label(meta(
                ui,
                "Esta versión no incluye reproductor. Puedes abrir el audio con otra aplicación.",
            ));
            ui.add_space(SPACE_8);
            ui.add_enabled_ui(std::path::Path::new(&wav_path).exists(), |ui| {
                if components::secondary_button(ui, Some(icons::PLAY), "Abrir audio").clicked() {
                    open_with_system(&wav_path);
                }
            });
        });
    }

    fn summaries_card(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let summaries = self.load_summaries(entry.id);
        let has_text = !self.transcript_text(entry).trim().is_empty();
        let generating: Vec<String> = self
            .generating_summaries
            .lock()
            .map(|g| g.get(&entry.id).cloned().unwrap_or_default())
            .unwrap_or_default();

        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::SPARKLE, "Resúmenes");

            if !self.ollama_available {
                ui.label(body_secondary(
                    ui,
                    "Para crear resúmenes necesitas la IA local (Ollama) instalada y en marcha.",
                ));
                ui.add_space(SPACE_8);
                if components::secondary_button(ui, Some(icons::GEAR), "Ver ajustes de IA")
                    .clicked()
                {
                    self.shell_view = super::ShellView::Settings;
                    self.settings_section = super::SettingsSection::Ollama;
                }
            } else if !has_text {
                ui.label(body_secondary(
                    ui,
                    "Esta grabación no tiene texto, así que no se puede resumir.",
                ));
            } else {
                ui.label(meta(ui, "Elige qué quieres obtener:"));
                ui.add_space(SPACE_4);
                ui.horizontal_wrapped(|ui| {
                    for (key, label, glyph) in SUMMARY_TEMPLATES {
                        let busy = generating.iter().any(|g| g == key);
                        let text = if busy {
                            format!("{} (creando…)", label)
                        } else {
                            label.to_string()
                        };
                        let clicked = ui
                            .add(
                                ActionButton::new(ButtonKind::Secondary, &text)
                                    .icon(if busy { icons::HOURGLASS } else { glyph })
                                    .tooltip("Crear este resumen con la IA local")
                                    .enabled(!busy),
                            )
                            .clicked();
                        if clicked {
                            self.generate_summary_for_recording(entry.id, key);
                        }
                    }
                });
            }

            if !summaries.is_empty() {
                ui.add_space(SPACE_12);
                for summary in &summaries {
                    self.summary_item(ui, summary);
                }
            }
        });
    }

    fn summary_item(&self, ui: &mut egui::Ui, summary: &Summary) {
        let p = palette(ui);
        if summary.content.trim().is_empty() || summary.content.starts_with("ERROR:") {
            ui.horizontal(|ui| {
                ui.label(icon(icons::WARNING_CIRCLE).color(p.destructive));
                ui.label(
                    body(format!(
                        "No se pudo crear el resumen «{}». Inténtalo de nuevo.",
                        summary_label(&summary.template)
                    ))
                    .color(p.destructive),
                );
            });
            return;
        }
        let heading = format!(
            "{} · {}",
            summary_label(&summary.template),
            summary.model_name.as_deref().unwrap_or("Ollama")
        );
        components::collapsible(
            ui,
            ("summary", summary.id),
            body(heading).strong(),
            false,
            |ui| {
                if summary.is_thinking_model
                    && self.settings.summary_thinking_policy == "show_for_debug"
                {
                    if let Some(raw) = &summary.raw_thinking {
                        ui.label(meta(ui, "Razonamiento del modelo"));
                        let mut text = raw.as_str();
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .desired_width(f32::INFINITY)
                                .desired_rows(4)
                                .font(editor_font()),
                        );
                        ui.add_space(SPACE_8);
                    }
                }
                let mut content = summary.content.as_str();
                ui.add(
                    egui::TextEdit::multiline(&mut content)
                        .desired_width(f32::INFINITY)
                        .desired_rows(6)
                        .font(editor_font()),
                );
                ui.add_space(SPACE_8);
                if components::secondary_button(ui, Some(icons::COPY), "Copiar").clicked() {
                    ui.output_mut(|o| o.copied_text = summary.content.clone());
                }
            },
        );
    }

    fn transcript_card(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let text = self.transcript_text(entry);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                components::card_title(ui, icons::FILE_TEXT, "Transcripción");
                if !text.trim().is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if components::ghost_icon_button(ui, icons::COPY, "Copiar transcripción")
                            .clicked()
                        {
                            ui.output_mut(|o| o.copied_text = text.clone());
                        }
                    });
                }
            });
            if text.trim().is_empty() {
                ui.label(body_secondary(ui, "No hay texto para esta grabación."));
            } else {
                let mut view = text.as_str();
                ui.add(
                    egui::TextEdit::multiline(&mut view)
                        .desired_width(f32::INFINITY)
                        .desired_rows(10)
                        .font(editor_font()),
                );
            }
        });
    }

    /// Transcript text of `entry`, read from disk once and cached by recording id.
    fn transcript_text(&mut self, entry: &RecordingEntry) -> String {
        match &self.detail_transcript {
            Some((id, text)) if *id == entry.id => text.clone(),
            _ => {
                let text = std::fs::read_to_string(&entry.filepath).unwrap_or_default();
                self.detail_transcript = Some((entry.id, text.clone()));
                text
            }
        }
    }

    /// Summaries of `id`, loaded from the database once and cached.
    fn load_summaries(&mut self, id: i64) -> Vec<Summary> {
        if !self.summaries_cache.contains_key(&id) {
            if let Some(db) = &self.db {
                match db.get_summaries_by_recording(id) {
                    Ok(summaries) => {
                        self.summaries_cache.insert(id, summaries);
                    }
                    Err(e) => eprintln!("[ui] Error cargando resúmenes de {}: {}", id, e),
                }
            }
        }
        self.summaries_cache.get(&id).cloned().unwrap_or_default()
    }
}

/// Opens a file or folder with the desktop's default application.
fn open_with_system(path: &str) {
    if let Err(e) = std::process::Command::new("xdg-open").arg(path).spawn() {
        eprintln!("[ui] No se pudo abrir {}: {}", path, e);
    }
}
