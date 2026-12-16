//! Detail view of the selected recording (central panel): header (title, date, origin,
//! local processing, Exportar, more actions) and the Resumen / Transcripción / Tareas /
//! Decisiones tabs. The single player lives at the bottom (see `player.rs`).

use eframe::egui::{self, Align, FontFamily, Layout};
use egui_phosphor::regular as icons;

use super::capture::{source_app_label, SOURCE_APPS};
use super::components::{self, ActionButton, ButtonKind, IconTextStyle};
use super::library::{
    favorite_button, RecordingAction, CATEGORY_MAX_CHARS, RECORDING_TITLE_MAX_CHARS,
};
use super::theme::*;
use super::{App, DetailTab, SummaryVariant, PHOSPHOR_FILL_FAMILY};
use crate::database::{latest_summary, RecordingEntry, Summary};
use crate::library_index::{display_title, long_date_label};
use crate::recording_filter::{category_options, same_category};

/// Transcript formats offered by "Exportar": (key, label), in the active language.
pub(super) fn export_formats() -> [(&'static str, &'static str); 5] {
    [
        ("txt", tr!(es: "Texto (.txt)", en: "Text (.txt)")),
        ("md", "Markdown (.md)"),
        (
            "json",
            tr!(es: "Datos JSON (.json)", en: "JSON data (.json)"),
        ),
        (
            "srt",
            tr!(es: "Subtítulos SRT (.srt)", en: "SRT subtitles (.srt)"),
        ),
        (
            "vtt",
            tr!(es: "Subtítulos VTT (.vtt)", en: "VTT subtitles (.vtt)"),
        ),
    ]
}

/// Summaries of the "Resumen" tab: (template, section title, create button, icon).
fn summary_kinds() -> [(&'static str, &'static str, &'static str, &'static str); 3] {
    [
        (
            "executive",
            tr!(es: "Resumen ejecutivo", en: "Executive summary"),
            tr!(es: "Crear resumen ejecutivo", en: "Create executive summary"),
            icons::FILE_TEXT,
        ),
        (
            "complete",
            tr!(es: "Resumen completo", en: "Full summary"),
            tr!(es: "Crear resumen completo", en: "Create full summary"),
            icons::ARTICLE,
        ),
        (
            "jira",
            tr!(es: "Tareas para Jira", en: "Jira tasks"),
            tr!(es: "Crear tareas para Jira", en: "Create Jira tasks"),
            icons::KANBAN,
        ),
    ]
}

impl App {
    pub(super) fn show_detail(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let mut actions = Vec::new();
        let mut nb_actions = Vec::new();
        self.take_pending_jump(entry);
        self.show_player_panel(ui, entry);
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                // Header and tabs stay fixed; only the tab content scrolls.
                ui.scope(|ui| {
                    ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                    self.detail_header(ui, entry, &mut actions);
                    ui.add_space(SPACE_16);
                    components::tab_bar(
                        ui,
                        &mut self.detail_tab,
                        &[
                            (
                                DetailTab::Transcript,
                                icons::ARTICLE,
                                tr!(es: "Transcripción", en: "Transcript"),
                            ),
                            (
                                DetailTab::Summary,
                                icons::FILE_TEXT,
                                tr!(es: "Resumen", en: "Summary"),
                            ),
                            (
                                DetailTab::Tasks,
                                icons::CHECK_CIRCLE,
                                tr!(es: "Tareas", en: "Tasks"),
                            ),
                            (
                                DetailTab::Decisions,
                                icons::GAVEL,
                                tr!(es: "Decisiones", en: "Decisions"),
                            ),
                        ],
                    );
                });
                let scroll_id = egui::Id::new(("detail_scroll", entry.id, self.detail_tab as u8));
                let to_top_id = scroll_id.with("to_top");
                let mut scroll = egui::ScrollArea::vertical()
                    .drag_to_scroll(false)
                    .id_source(scroll_id)
                    .auto_shrink([false, false]);
                if ui
                    .data_mut(|d| d.remove_temp::<bool>(to_top_id))
                    .unwrap_or(false)
                {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                let output = scroll.show(ui, |ui| {
                    ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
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
                    match self.detail_tab {
                        DetailTab::Summary => {
                            self.meeting_card(ui, entry);
                            self.moments_card(ui, entry);
                            let has_legacy = !self.load_summaries(entry.id).is_empty();
                            if !self.notebook_summary_tab(ui, entry, has_legacy, &mut nb_actions) {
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
                if components::back_to_top_button(
                    ui,
                    to_top_id,
                    output.inner_rect,
                    output.state.offset.y,
                ) {
                    ui.data_mut(|d| d.insert_temp(to_top_id, true));
                    ui.ctx().request_repaint();
                }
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
            // The origin menu is a MIN_TARGET-high button: give the whole row that height
            // so the plain labels are centred on it instead of sitting at the top.
            ui.set_row_height(MIN_TARGET);
            let style = IconTextStyle::body(p.text_secondary);
            let separator = |ui: &mut egui::Ui| components::icon_text_separator(ui, &style);
            let date = long_date_label(&entry.created_at);
            components::icon_text_inline(ui, icons::CALENDAR_BLANK, &date, style.clone());
            separator(ui);
            components::icon_text_inline(
                ui,
                icons::CLOCK,
                &entry.duration_display(),
                style.clone(),
            );
            if !compact {
                separator(ui);
                origin_and_privacy(ui, entry, p, actions);
            }
        });
        if compact {
            ui.horizontal_wrapped(|ui| {
                ui.set_row_height(MIN_TARGET);
                origin_and_privacy(ui, entry, p, actions);
            });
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
                        .tooltip(tr!(es: "Cambiar el nombre", en: "Rename")),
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
                    .hint_text(tr!(es: "Nombre de la grabación", en: "Recording name"))
                    .char_limit(RECORDING_TITLE_MAX_CHARS)
                    .desired_width((ui.available_width() - MIN_TARGET * 6.0).max(MIN_TARGET * 4.0)),
            );
            if self.rename_focus_pending {
                field.request_focus();
                self.rename_focus_pending = false;
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let save =
                components::primary_button(ui, Some(icons::CHECK), tr!(es: "Guardar", en: "Save"))
                    .clicked();
            let cancel =
                components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel")).clicked();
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
        let label = category_label(current);
        let choices = category_options(&self.recording_categories);
        components::menu_button(
            ui,
            icons::TAG,
            &label,
            tr!(es: "Asignar una categoría", en: "Assign a category"),
            |ui| {
                let check = |selected: bool| {
                    if selected {
                        icons::CHECK
                    } else {
                        icons::DOT_OUTLINE
                    }
                };
                if components::menu_item(
                    ui,
                    check(current.is_none()),
                    tr!(es: "Sin categoría", en: "No category"),
                )
                .clicked()
                {
                    actions.push(RecordingAction::SetCategory {
                        id: entry.id,
                        category: None,
                    });
                    ui.close_menu();
                }
                for option in &choices {
                    let selected = current.is_some_and(|c| same_category(c, option));
                    let shown = crate::recording_filter::category_label(option);
                    if components::menu_item(ui, check(selected), shown).clicked() {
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
                            .hint_text(tr!(es: "Nueva categoría", en: "New category"))
                            .char_limit(CATEGORY_MAX_CHARS)
                            .desired_width(MENU_WIDTH - MIN_TARGET - SPACE_16),
                    );
                    let has_text = !self.new_category_buffer.trim().is_empty();
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let add = ui
                    .add_enabled_ui(has_text, |ui| {
                        components::ghost_icon_button(
                            ui,
                            icons::PLUS,
                            tr!(es: "Crear y asignar categoría", en: "Create and assign category"),
                        )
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
            },
        );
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
            tr!(es: "Exportar", en: "Export"),
            tr!(
                es: "Guardar la transcripción o el audio en otro formato",
                en: "Save the transcript or the audio in another format"
            ),
            |ui| {
                ui.label(meta(ui, tr!(es: "Transcripción", en: "Transcript")));
                for (format, label) in export_formats() {
                    if components::menu_item(ui, icons::FILE_TEXT, label).clicked() {
                        actions.push(RecordingAction::Export {
                            id: entry.id,
                            format,
                        });
                        ui.close_menu();
                    }
                }
                ui.separator();
                let options = self.audio_export_options(entry.id);
                let state = self.audio_export_state(entry.id);
                if let Some(pick) = super::audio_export::audio_menu_items(ui, &options, state) {
                    actions.push(RecordingAction::ExportAudio { id: entry.id, pick });
                }
                ui.separator();
                if components::menu_item(
                    ui,
                    icons::FOLDER_OPEN,
                    tr!(
                        es: "Mostrar el audio (.wav) en su carpeta",
                        en: "Show the audio (.wav) in its folder"
                    ),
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
        let can_summarize = self.ai_ready() && !self.transcript_text(entry).trim().is_empty();
        components::menu_button(
            ui,
            icons::DOTS_THREE,
            "",
            tr!(es: "Más acciones", en: "More actions"),
            |ui| {
                let recalc = ui.add(
                    ActionButton::new(
                        ButtonKind::Ghost,
                        tr!(es: "Recalcular resúmenes", en: "Redo summaries"),
                    )
                    .icon(icons::ARROWS_CLOCKWISE)
                    .tooltip(if can_summarize {
                        tr!(
                            es: "Volver a crear los resúmenes con la IA",
                            en: "Create the summaries again with the AI"
                        )
                    } else {
                        tr!(
                            es: "Hace falta la IA lista (Ajustes → IA) y una grabación con texto",
                            en: "Needs the AI ready (Settings > AI) and a recording with text"
                        )
                    })
                    .enabled(can_summarize)
                    .full_width(),
                );
                if recalc.clicked() {
                    actions.push(RecordingAction::RegenerateSummaries(entry.id));
                    ui.close_menu();
                }
                if components::menu_item(
                    ui,
                    icons::FOLDER_OPEN,
                    tr!(es: "Mostrar archivos", en: "Show files"),
                )
                .clicked()
                {
                    if let Some(parent) = std::path::Path::new(&entry.filepath).parent() {
                        open_with_system(&parent.to_string_lossy());
                    }
                    ui.close_menu();
                }
                if components::menu_item(
                    ui,
                    icons::FILE_TEXT,
                    tr!(es: "Abrir la transcripción", en: "Open the transcript"),
                )
                .clicked()
                {
                    open_with_system(&entry.filepath);
                    ui.close_menu();
                }
                if super::library::copy_transcript_item(ui, entry) {
                    actions.push(RecordingAction::CopyTranscript { id: entry.id });
                    ui.close_menu();
                }
                ui.separator();
                if components::danger_menu_item(
                    ui,
                    icons::TRASH,
                    tr!(es: "Enviar a la papelera", en: "Move to trash"),
                )
                .clicked()
                {
                    actions.push(RecordingAction::MoveToTrash(vec![entry.id]));
                    ui.close_menu();
                }
            },
        );
    }

    /// Explains why AI content can't be created and returns `true`; `false` when it can.
    fn ai_blocker(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) -> bool {
        if !self.ai_ready() {
            let reason = self.ai_missing_reason();
            ui.label(body_secondary(ui, reason));
            ui.add_space(SPACE_8);
            if components::secondary_button(
                ui,
                Some(icons::GEAR),
                tr!(es: "Ver ajustes de IA", en: "AI settings"),
            )
            .clicked()
            {
                self.shell_view = super::ShellView::Settings;
                self.settings_section = super::SettingsSection::Ollama;
            }
            return true;
        }
        if self.transcript_text(entry).trim().is_empty() {
            ui.label(body_secondary(
                ui,
                tr!(
                    es: "Esta grabación no tiene texto, así que la IA no puede analizarla.",
                    en: "This recording has no text, so the AI can't analyze it."
                ),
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
                    (
                        SummaryVariant::Executive,
                        tr!(es: "Ejecutivo", en: "Executive"),
                    ),
                    (SummaryVariant::Complete, tr!(es: "Completo", en: "Full")),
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
                components::card_title(ui, icons::SPARKLE,
                    tr!(es: "Todavía no hay resumen", en: "No summary yet"),
                );
                if self.ai_blocker(ui, entry) {
                    return;
                }
                ui.label(body_secondary(
                    ui,
                    tr!(
                        es: "La IA local puede leer la transcripción y escribir un resumen. Todo se \
                     hace en tu equipo.",
                        en: "The local AI can read the transcript and write a summary. Everything \
                     happens on your computer."
                    ),
                ));
                ui.add_space(SPACE_12);
                let busy = generating.iter().any(|g| g == "executive");
                if busy {
                    busy_label(
                        ui,
                        tr!(
                            es: "Creando el resumen… puede tardar unos minutos.",
                            en: "Creating the summary… this may take a few minutes."
                        ),
                    );
                } else if components::primary_button(ui, Some(icons::SPARKLE), tr!(es: "Crear resumen", en: "Create summary"))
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

        let kinds = summary_kinds();
        let missing: Vec<_> = kinds
            .iter()
            .filter(|(template, ..)| latest_summary(&summaries, template).is_none())
            .collect();
        if !missing.is_empty() && self.ai_ready() {
            ui.add_space(SPACE_16);
            ui.label(meta(
                ui,
                tr!(es: "También puedes crear:", en: "You can also create:"),
            ));
            ui.add_space(SPACE_4);
            ui.horizontal_wrapped(|ui| {
                for (template, _, create, glyph) in missing {
                    let busy = generating.iter().any(|g| g == template);
                    let label = if busy {
                        trf!(es: "{create} (creando…)", en: "{create} (creating…)")
                    } else {
                        create.to_string()
                    };
                    if ui
                        .add(
                            ActionButton::new(ButtonKind::Secondary, &label)
                                .icon(if busy { icons::HOURGLASS } else { glyph })
                                .tooltip(tr!(es: "Crear con la IA local", en: "Create with the local AI"))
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
                components::control_row(ui, |ui| {
                    components::icon_text(
                        ui,
                        icons::WARNING_CIRCLE,
                        &trf!(es: "No se pudo crear «{title_text}».", en: "Couldn't create \"{title_text}\"."),
                        IconTextStyle::body(p.destructive),
                    );
                    if components::secondary_button(ui, Some(icons::ARROWS_CLOCKWISE), tr!(es: "Reintentar", en: "Retry"))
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
                            ui.label(meta(ui, tr!(es: "Razonamiento del modelo", en: "Model reasoning")));
                            ui.add(egui::Label::new(meta(ui, raw.as_str())).wrap(true));
                            ui.add_space(SPACE_8);
                        }
                    }
                    ui.add(egui::Label::new(body(summary.content.trim())).wrap(true));
                    ui.add_space(SPACE_8);
                    ui.horizontal(|ui| {
                        if components::ghost_button(ui, Some(icons::COPY), tr!(es: "Copiar", en: "Copy")).clicked() {
                            ui.output_mut(|o| o.copied_text = summary.content.clone());
                        }
                        if let Some(model) = &summary.model_name {
                            ui.label(meta(ui, trf!(es: "Creado con {model}", en: "Created with {model}")));
                        }
                    });
                },
            );
        });
    }

    /// Meeting of `entry`, its speaking times and chat notices, read from the database
    /// once per recording (`None` when it was not captured during a Google Meet call).
    fn detail_meeting(&mut self, entry: &RecordingEntry) -> Option<super::DetailMeeting> {
        if let Some((id, cached)) = &self.detail_meeting {
            if *id == entry.id {
                return cached.clone();
            }
        }
        let loaded = self.db.as_ref().and_then(|db| {
            let record = match crate::meeting::meeting_of_recording(db.conn(), entry.id) {
                Ok(record) => record?,
                Err(e) => {
                    eprintln!("[ui] Error cargando la reunión de {}: {}", entry.id, e);
                    return None;
                }
            };
            let timeline = crate::meeting::timeline_of_recording(db.conn(), entry.id)
                .unwrap_or_else(|e| {
                    eprintln!("[ui] Error cargando los turnos de {}: {}", entry.id, e);
                    Vec::new()
                });
            let speaking = crate::meeting::speaking_times(&timeline, entry.duration_secs);
            let notices = crate::meeting::consent_notices_of_recording(db.conn(), entry.id)
                .unwrap_or_else(|e| {
                    eprintln!("[ui] Error cargando los avisos de {}: {}", entry.id, e);
                    Vec::new()
                });
            Some((record, speaking, notices))
        });
        self.detail_meeting = Some((entry.id, loaded.clone()));
        loaded
    }

    /// "Reunión de Google Meet" card: title or code, code, start, length, the people in
    /// the call and the recording notices sent in the chat. Nothing for recordings
    /// without meeting data.
    fn meeting_card(&mut self, ui: &mut egui::Ui, entry: &RecordingEntry) {
        let Some((record, speaking, notices)) = self.detail_meeting(entry) else {
            return;
        };
        let card = crate::meeting::meeting_card(&record, &speaking);
        let p = palette(ui);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(
                ui,
                icons::VIDEO_CAMERA,
                tr!(es: "Reunión de Google Meet", en: "Google Meet meeting"),
            );
            ui.add(egui::Label::new(body(&card.heading)).wrap(true));
            let started = card
                .started_at_ms
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|t| {
                    let local = t.with_timezone(&chrono::Local).naive_local();
                    crate::i18n::format_date_time(crate::i18n::lang(), local)
                });
            let duration = card
                .duration_secs
                .map(crate::models::download::format_duration);
            if card.code.is_some() || started.is_some() || duration.is_some() {
                ui.add_space(SPACE_4);
                let style = IconTextStyle::meta(p.text_secondary);
                ui.horizontal_wrapped(|ui| {
                    let mut first = true;
                    let mut item = |ui: &mut egui::Ui, glyph: &str, text: &str, tip: &str| {
                        if !first {
                            components::icon_text_separator(ui, &style);
                        }
                        first = false;
                        components::icon_text_inline(ui, glyph, text, style.clone())
                            .on_hover_text(tip);
                    };
                    if let Some(code) = &card.code {
                        item(
                            ui,
                            icons::HASH,
                            code,
                            tr!(es: "Código de la reunión", en: "Meeting code"),
                        );
                    }
                    if let Some(started) = &started {
                        item(
                            ui,
                            icons::CALENDAR_BLANK,
                            started,
                            tr!(es: "Inicio de la reunión", en: "Meeting start"),
                        );
                    }
                    if let Some(duration) = &duration {
                        item(
                            ui,
                            icons::CLOCK,
                            duration,
                            tr!(es: "Duración de la reunión", en: "Meeting length"),
                        );
                    }
                });
            }
            ui.add_space(SPACE_12);
            let count = card.participants.len();
            components::icon_text(
                ui,
                icons::USERS,
                &trn!(
                    count,
                    es: ["{count} participante", "{count} participantes"],
                    en: ["{count} participant", "{count} participants"]
                ),
                IconTextStyle::meta(p.text_secondary),
            );
            ui.add_space(SPACE_4);
            if card.participants.is_empty() {
                ui.label(body_secondary(
                    ui,
                    tr!(es: "Sin participantes detectados", en: "No participants detected"),
                ));
            } else {
                ui.horizontal_wrapped(|ui| {
                    for participant in &card.participants {
                        components::tech_badge(ui, &crate::meeting::participant_label(participant));
                    }
                });
                if card.participants.iter().any(|p| p.speaking_secs.is_some()) {
                    ui.add_space(SPACE_4);
                    ui.add(
                        egui::Label::new(meta(
                            ui,
                            tr!(
                                es: "El tiempo junto a cada nombre es aproximado: sale de quién \
                                     hablaba en la reunión mientras se grababa.",
                                en: "The time next to each name is approximate: it comes from \
                                     who was speaking in the call while recording."
                            ),
                        ))
                        .wrap(true),
                    );
                }
            }
            if !notices.is_empty() {
                ui.add_space(SPACE_12);
                for notice in &notices {
                    let time = chrono::DateTime::from_timestamp_millis(notice.sent_at_ms)
                        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
                        .unwrap_or_default();
                    let line = components::icon_text(
                        ui,
                        icons::CHAT_CIRCLE_TEXT,
                        &crate::meeting::consent_notice_label(&time, notice.participants.len()),
                        IconTextStyle::meta(p.text_secondary),
                    );
                    // Who was in the call when it was sent.
                    let names: Vec<&str> = notice.participants.iter().map(String::as_str).collect();
                    if !names.is_empty() {
                        line.on_hover_text(crate::i18n::join_names(&names));
                    }
                }
            }
        });
        ui.add_space(SPACE_16);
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
/// Declared origin (an editable menu) and the local-processing note.
fn origin_and_privacy(
    ui: &mut egui::Ui,
    entry: &RecordingEntry,
    p: &Palette,
    actions: &mut Vec<RecordingAction>,
) {
    let current = entry
        .source_app
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let style = IconTextStyle::body(p.text_secondary);
    let shown = current.map_or(
        tr!(es: "Origen sin indicar", en: "Unknown source"),
        source_app_label,
    );
    components::ghost_menu_label_button(
        ui,
        icons::MICROPHONE,
        shown,
        tr!(
            es: "Cambiar origen: aplicación o reunión de la que vino el audio",
            en: "Change source: app or meeting the audio came from"
        ),
        |ui| {
            let check = |selected: bool| {
                if selected {
                    icons::CHECK
                } else {
                    icons::DOT_OUTLINE
                }
            };
            let mut choose = |ui: &mut egui::Ui, source_app: Option<&str>| {
                actions.push(RecordingAction::SetSourceApp {
                    id: entry.id,
                    source_app: source_app.map(str::to_string),
                });
                ui.close_menu();
            };
            if components::menu_item(
                ui,
                check(current.is_none()),
                tr!(es: "Sin indicar", en: "Not set"),
            )
            .clicked()
            {
                choose(ui, None);
            }
            for app in SOURCE_APPS {
                let selected = current == Some(app);
                if components::menu_item(ui, check(selected), source_app_label(app)).clicked() {
                    choose(ui, Some(app));
                }
            }
            // A value saved by an older version that isn't in the list stays visible.
            if let Some(other) = current.filter(|c| !SOURCE_APPS.contains(c)) {
                if components::menu_item(ui, check(true), other).clicked() {
                    ui.close_menu();
                }
            }
        },
    );
    components::icon_text_separator(ui, &style);
    components::icon_text_inline(
        ui,
        icons::SHIELD_CHECK,
        tr!(es: "Procesamiento local", en: "Local processing"),
        style,
    )
    .on_hover_text(tr!(
        es: "El audio, el texto y los resúmenes se crean en tu equipo. No se envían a internet.",
        en: "Audio, text and summaries are created on your computer. Nothing is sent online."
    ));
}

fn busy_label(ui: &mut egui::Ui, text: &str) {
    let style = IconTextStyle::body(palette(ui).text_secondary);
    components::icon_text(ui, icons::HOURGLASS, text, style);
}

/// Title and icon of a summary section.
fn section_title(template: &str) -> (&'static str, &'static str) {
    match template {
        "executive" => (
            tr!(es: "Resumen ejecutivo", en: "Executive summary"),
            icons::FILE_TEXT,
        ),
        "complete" => (
            tr!(es: "Resumen completo", en: "Full summary"),
            icons::ARTICLE,
        ),
        "tasks" => (tr!(es: "Tareas", en: "Tasks"), icons::CHECK_CIRCLE),
        "decisions" => (tr!(es: "Decisiones", en: "Decisions"), icons::GAVEL),
        "jira" => (tr!(es: "Tareas para Jira", en: "Jira tasks"), icons::KANBAN),
        _ => (tr!(es: "Resumen", en: "Summary"), icons::SPARKLE),
    }
}

/// "Categoría: …" label of the category menu (default categories are translated; the
/// ones people typed are shown as stored).
fn category_label(current: Option<&str>) -> String {
    let category = current
        .map(crate::recording_filter::category_label)
        .unwrap_or(tr!(es: "ninguna", en: "none"));
    trf!(es: "Categoría: {category}", en: "Category: {category}")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with_lang, Lang};

    #[test]
    fn category_label_in_both_languages() {
        assert_eq!(category_label(None), "Categoría: ninguna");
        assert_eq!(category_label(Some("Cliente")), "Categoría: Cliente");
        with_lang(Lang::En, || {
            assert_eq!(category_label(None), "Category: none");
            assert_eq!(section_title("jira").0, "Jira tasks");
            assert_eq!(export_formats()[0].1, "Text (.txt)");
        });
    }
}
