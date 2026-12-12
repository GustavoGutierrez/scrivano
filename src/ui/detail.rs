//! Detail view of the selected recording (central panel): header (title, date, origin,
//! local processing, Exportar, more actions) and the Resumen / Transcripción / Tareas /
//! Decisiones tabs. The single player lives at the bottom (see `player.rs`).

use eframe::egui::{self, Align, FontFamily, Layout};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle};
use super::library::{
    favorite_button, RecordingAction, CATEGORY_MAX_CHARS, RECORDING_TITLE_MAX_CHARS,
};
use super::theme::*;
use super::{App, DetailTab, SummaryVariant, PHOSPHOR_FILL_FAMILY};
use crate::database::{latest_summary, RecordingEntry, Summary};
use crate::library_index::{display_title, long_date_label};
use crate::recording_filter::{category_options, same_category};

/// Transcript formats offered by "Exportar": (key, label).
pub(super) const EXPORT_FORMATS: [(&str, &str); 5] = [
    ("txt", "Texto (.txt)"),
    ("md", "Markdown (.md)"),
    ("json", "Datos JSON (.json)"),
    ("srt", "Subtítulos SRT (.srt)"),
    ("vtt", "Subtítulos VTT (.vtt)"),
];

/// Summaries of the "Resumen" tab: (template, section title, create button, icon).
const SUMMARY_KINDS: [(&str, &str, &str, &str); 3] = [
    (
        "executive",
        "Resumen ejecutivo",
        "Crear resumen ejecutivo",
        icons::FILE_TEXT,
    ),
    (
        "complete",
        "Resumen completo",
        "Crear resumen completo",
        icons::ARTICLE,
    ),
    (
        "jira",
        "Tareas para Jira",
        "Crear tareas para Jira",
        icons::KANBAN,
    ),
];

impl App {
    pub(super) fn show_detail(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let mut actions = Vec::new();
        let mut nb_actions = Vec::new();
        self.take_pending_jump(entry);
        self.show_player_panel(ui, entry);
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_source(("detail_scroll", entry.id, self.detail_tab as u8))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                        self.detail_header(ui, entry, &mut actions);
                        ui.add_space(SPACE_16);
                        // Audio still being saved for this recording.
                        if self.job_recording_id() == Some(entry.id) {
                            components::card_frame(ui).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                self.processing_card(ui);
                            });
                            ui.add_space(SPACE_16);
                        }
                        // Text and AI jobs: progress, cancel, retry, "Transcribir ahora".
                        self.notebook_status(ui, entry, &mut nb_actions);
                        components::tab_bar(
                            ui,
                            &mut self.detail_tab,
                            &[
                                (DetailTab::Summary, icons::FILE_TEXT, "Resumen"),
                                (DetailTab::Transcript, icons::ARTICLE, "Transcripción"),
                                (DetailTab::Tasks, icons::CHECK_CIRCLE, "Tareas"),
                                (DetailTab::Decisions, icons::GAVEL, "Decisiones"),
                            ],
                        );
                        ui.add_space(SPACE_16);
                        match self.detail_tab {
                            DetailTab::Summary => {
                                let has_legacy = !self.load_summaries(entry.id).is_empty();
                                if !self.notebook_summary_tab(
                                    ui,
                                    entry,
                                    has_legacy,
                                    &mut nb_actions,
                                ) {
                                    if has_legacy {
                                        self.legacy_notes_banner(ui, entry, &mut nb_actions);
                                    }
                                    self.summary_tab(ui, entry, &mut actions);
                                }
                            }
                            DetailTab::Transcript => self.transcript_tab(ui, entry),
                            DetailTab::Tasks => self.notebook_tasks_tab(ui, entry, &mut nb_actions),
                            DetailTab::Decisions => {
                                self.notebook_decisions_tab(ui, entry, &mut nb_actions)
                            }
                        }
                        ui.add_space(SPACE_24);
                    });
            });
        for action in nb_actions {
            self.apply_nb_action(entry, action);
        }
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
        let compact = ui.available_width() < COMPACT_WIDTH;
        if self.editing_recording_id == Some(entry.id) {
            self.rename_row(ui, entry, actions);
        } else if compact {
            ui.add(egui::Label::new(title(display_title(entry))).wrap(true));
            ui.add_space(SPACE_8);
            ui.horizontal(|ui| {
                self.export_menu(ui, entry, actions);
                self.more_menu(ui, entry, actions);
            });
        } else {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.more_menu(ui, entry, actions);
                    self.export_menu(ui, entry, actions);
                    ui.with_layout(
                        Layout::left_to_right(Align::Center).with_main_wrap(true),
                        |ui| {
                            ui.add(egui::Label::new(title(display_title(entry))).wrap(true));
                        },
                    );
                });
            });
        }

        let p = palette(ui);
        ui.horizontal_wrapped(|ui| {
            let style = IconTextStyle::body(p.text_secondary);
            let separator = |ui: &mut egui::Ui| components::icon_text_separator(ui, &style);
            let date = long_date_label(&entry.created_at);
            components::icon_text(ui, icons::CALENDAR_BLANK, &date, style.clone());
            separator(ui);
            components::icon_text(ui, icons::CLOCK, &entry.duration_display(), style.clone());
            if !compact {
                separator(ui);
                origin_and_privacy(ui, entry, p);
            }
        });
        if compact {
            ui.horizontal_wrapped(|ui| origin_and_privacy(ui, entry, p));
        }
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
                        .tooltip("Cambiar el nombre"),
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

    fn export_menu(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        actions: &mut Vec<RecordingAction>,
    ) {
        components::menu_button(
            ui,
            icons::EXPORT,
            "Exportar",
            "Guardar la transcripción en otro formato",
            |ui| {
                ui.label(meta(ui, "Transcripción"));
                for (format, label) in EXPORT_FORMATS {
                    if components::menu_item(ui, icons::FILE_TEXT, label).clicked() {
                        actions.push(RecordingAction::Export {
                            id: entry.id,
                            format,
                        });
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

    /// "⋯": recalculate summaries, show the files, open the text, send to the trash.
    fn more_menu(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        actions: &mut Vec<RecordingAction>,
    ) {
        let can_summarize = self.ollama_available && !self.transcript_text(entry).trim().is_empty();
        components::menu_button(ui, icons::DOTS_THREE, "", "Más acciones", |ui| {
            let recalc = ui.add(
                ActionButton::new(ButtonKind::Ghost, "Recalcular resúmenes")
                    .icon(icons::ARROWS_CLOCKWISE)
                    .tooltip(if can_summarize {
                        "Volver a crear los resúmenes con la IA local"
                    } else {
                        "Hace falta la IA local (Ollama) y una grabación con texto"
                    })
                    .enabled(can_summarize)
                    .full_width(),
            );
            if recalc.clicked() {
                actions.push(RecordingAction::RegenerateSummaries(entry.id));
                ui.close_menu();
            }
            if components::menu_item(ui, icons::FOLDER_OPEN, "Mostrar archivos").clicked() {
                if let Some(parent) = std::path::Path::new(&entry.filepath).parent() {
                    open_with_system(&parent.to_string_lossy());
                }
                ui.close_menu();
            }
            if components::menu_item(ui, icons::FILE_TEXT, "Abrir la transcripción").clicked() {
                open_with_system(&entry.filepath);
                ui.close_menu();
            }
            ui.separator();
            if components::danger_menu_item(ui, icons::TRASH, "Enviar a la papelera").clicked() {
                actions.push(RecordingAction::MoveToTrash(vec![entry.id]));
                ui.close_menu();
            }
        });
    }

    /// Explains why AI content can't be created and returns `true`; `false` when it can.
    fn ai_blocker(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) -> bool {
        if !self.ollama_available {
            ui.label(body_secondary(
                ui,
                "Para crear resúmenes, tareas y decisiones necesitas la IA local (Ollama) \
                 instalada y en marcha.",
            ));
            ui.add_space(SPACE_8);
            if components::secondary_button(ui, Some(icons::GEAR), "Ver ajustes de IA").clicked() {
                self.shell_view = super::ShellView::Settings;
                self.settings_section = super::SettingsSection::Ollama;
            }
            return true;
        }
        if self.transcript_text(entry).trim().is_empty() {
            ui.label(body_secondary(
                ui,
                "Esta grabación no tiene texto, así que la IA no puede analizarla.",
            ));
            return true;
        }
        false
    }

    fn generating(&self, recording_id: i64) -> Vec<String> {
        self.generating_summaries
            .lock()
            .map(|g| g.get(&recording_id).cloned().unwrap_or_default())
            .unwrap_or_default()
    }

    fn summary_tab(
        &mut self,
        ui: &mut egui::Ui,
        entry: &RecordingEntry,
        actions: &mut Vec<RecordingAction>,
    ) {
        let summaries = self.load_summaries(entry.id);
        let generating = self.generating(entry.id);
        let executive = latest_summary(&summaries, "executive");
        let complete = latest_summary(&summaries, "complete");

        if executive.is_some() && complete.is_some() {
            components::segmented(
                ui,
                &mut self.summary_variant,
                &[
                    (SummaryVariant::Executive, "Ejecutivo"),
                    (SummaryVariant::Complete, "Completo"),
                ],
            );
            ui.add_space(SPACE_12);
        }
        let main = match (self.summary_variant, executive, complete) {
            (SummaryVariant::Complete, _, Some(c)) => Some(c),
            (_, Some(e), _) => Some(e),
            (_, None, c) => c,
        };
        let mut shown_any = false;
        if let Some(summary) = main {
            self.summary_section(ui, entry.id, summary, true, actions);
            shown_any = true;
        }
        if let Some(jira) = latest_summary(&summaries, "jira") {
            ui.add_space(SPACE_12);
            self.summary_section(ui, entry.id, jira, false, actions);
            shown_any = true;
        }

        if !shown_any {
            components::card_frame(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                components::card_title(ui, icons::SPARKLE, "Todavía no hay resumen");
                if self.ai_blocker(ui, entry) {
                    return;
                }
                ui.label(body_secondary(
                    ui,
                    "La IA local puede leer la transcripción y escribir un resumen. Todo se \
                     hace en tu equipo.",
                ));
                ui.add_space(SPACE_12);
                let busy = generating.iter().any(|g| g == "executive");
                if busy {
                    busy_label(ui, "Creando el resumen… puede tardar unos minutos.");
                } else if components::primary_button(ui, Some(icons::SPARKLE), "Crear resumen")
                    .clicked()
                {
                    actions.push(RecordingAction::GenerateSummary {
                        id: entry.id,
                        template: "executive",
                    });
                }
            });
            return;
        }

        let missing: Vec<_> = SUMMARY_KINDS
            .iter()
            .filter(|(template, ..)| latest_summary(&summaries, template).is_none())
            .collect();
        if !missing.is_empty() && self.ollama_available {
            ui.add_space(SPACE_16);
            ui.label(meta(ui, "También puedes crear:"));
            ui.add_space(SPACE_4);
            ui.horizontal_wrapped(|ui| {
                for (template, _, create, glyph) in missing {
                    let busy = generating.iter().any(|g| g == template);
                    let label = if busy {
                        format!("{} (creando…)", create)
                    } else {
                        create.to_string()
                    };
                    if ui
                        .add(
                            ActionButton::new(ButtonKind::Secondary, &label)
                                .icon(if busy { icons::HOURGLASS } else { glyph })
                                .tooltip("Crear con la IA local")
                                .enabled(!busy),
                        )
                        .clicked()
                    {
                        actions.push(RecordingAction::GenerateSummary {
                            id: entry.id,
                            template,
                        });
                    }
                }
            });
        }
    }

    /// Collapsible card for one summary. The collapse state is stored per recording and
    /// summary type, so it survives regenerating the summary.
    fn summary_section(
        &self,
        ui: &mut egui::Ui,
        recording_id: i64,
        summary: &Summary,
        default_open: bool,
        actions: &mut Vec<RecordingAction>,
    ) {
        let p = palette(ui);
        let (title_text, glyph) = section_title(&summary.template);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if summary.content.trim().is_empty() || summary.content.starts_with("ERROR:") {
                ui.horizontal_wrapped(|ui| {
                    components::icon_text(
                        ui,
                        icons::WARNING_CIRCLE,
                        &format!("No se pudo crear «{}».", title_text),
                        IconTextStyle::body(p.destructive),
                    );
                    if components::secondary_button(ui, Some(icons::ARROWS_CLOCKWISE), "Reintentar")
                        .clicked()
                    {
                        actions.push(RecordingAction::GenerateSummary {
                            id: recording_id,
                            template: template_key(&summary.template),
                        });
                    }
                });
                return;
            }
            components::collapsible(
                ui,
                ("summary_section", recording_id, summary.template.as_str()),
                section(format!("{}  {}", glyph, title_text)),
                default_open,
                |ui| {
                    if summary.is_thinking_model
                        && self.settings.summary_thinking_policy == "show_for_debug"
                    {
                        if let Some(raw) = &summary.raw_thinking {
                            ui.label(meta(ui, "Razonamiento del modelo"));
                            ui.add(egui::Label::new(meta(ui, raw.as_str())).wrap(true));
                            ui.add_space(SPACE_8);
                        }
                    }
                    ui.add(egui::Label::new(body(summary.content.trim())).wrap(true));
                    ui.add_space(SPACE_8);
                    ui.horizontal(|ui| {
                        if components::ghost_button(ui, Some(icons::COPY), "Copiar").clicked() {
                            ui.output_mut(|o| o.copied_text = summary.content.clone());
                        }
                        if let Some(model) = &summary.model_name {
                            ui.label(meta(ui, format!("Creado con {}", model)));
                        }
                    });
                },
            );
        });
    }

    /// Transcript text of `entry`, read from disk once and cached by recording id.
    pub(super) fn transcript_text(&mut self, entry: &RecordingEntry) -> String {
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
    pub(super) fn load_summaries(&mut self, id: i64) -> Vec<Summary> {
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

/// "Origen" and "Procesamiento local" metadata of the header.
fn origin_and_privacy(ui: &mut egui::Ui, entry: &RecordingEntry, p: &Palette) {
    let origin = entry
        .source_app
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let style = IconTextStyle::body(p.text_secondary);
    let origin = origin.unwrap_or("Origen sin indicar");
    components::icon_text(ui, icons::MICROPHONE, origin, style.clone())
        .on_hover_text("Aplicación o reunión de la que vino el audio");
    components::icon_text_separator(ui, &style);
    components::icon_text(ui, icons::SHIELD_CHECK, "Procesamiento local", style).on_hover_text(
        "El audio, el texto y los resúmenes se crean en tu equipo. No se envían a internet.",
    );
}

fn busy_label(ui: &mut egui::Ui, text: &str) {
    let style = IconTextStyle::body(palette(ui).text_secondary);
    components::icon_text(ui, icons::HOURGLASS, text, style);
}

/// Title and icon of a summary section.
fn section_title(template: &str) -> (&'static str, &'static str) {
    match template {
        "executive" => ("Resumen ejecutivo", icons::FILE_TEXT),
        "complete" => ("Resumen completo", icons::ARTICLE),
        "tasks" => ("Tareas", icons::CHECK_CIRCLE),
        "decisions" => ("Decisiones", icons::GAVEL),
        "jira" => ("Tareas para Jira", icons::KANBAN),
        _ => ("Resumen", icons::SPARKLE),
    }
}

/// Static key for a stored template name (unknown ones regenerate as executive).
fn template_key(template: &str) -> &'static str {
    match template {
        "complete" => "complete",
        "tasks" => "tasks",
        "decisions" => "decisions",
        "jira" => "jira",
        _ => "executive",
    }
}
