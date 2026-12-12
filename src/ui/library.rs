//! Left panel: the recordings library (search, filter, date groups, rows) and the
//! settings navigation. Also owns the deferred `RecordingAction`s.

use eframe::egui::{self, FontFamily, FontId, Rect, Sense, Stroke, Vec2};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind};
use super::theme::*;
use super::{App, SettingsSection, ShellView, PHOSPHOR_FILL_FAMILY};
use crate::database::{Database, RecordingEntry};
use crate::library_index::{
    display_title, group_entries, local_today, matches_query, row_time_label, DateGroup,
};
use crate::recording_filter::{matches_filter, same_category, RecordingFilter};

/// Maximum characters accepted by the rename field.
pub(super) const RECORDING_TITLE_MAX_CHARS: usize = 120;
/// Maximum characters accepted for a custom category.
pub(super) const CATEGORY_MAX_CHARS: usize = 40;

/// Id of the library search field (used to focus it with Ctrl+K).
const SEARCH_FIELD_ID: &str = "library_search";

/// User intents collected while rendering and applied afterwards, so rendering never
/// mutates the database while entries are being iterated.
pub(super) enum RecordingAction {
    Select(i64),
    StartRename { id: i64, current: String },
    SaveRename { id: i64 },
    CancelRename,
    ToggleFavorite { id: i64, favorite: bool },
    SetCategory { id: i64, category: Option<String> },
    RequestDelete(i64),
}

impl App {
    pub(super) fn show_library_sidebar(&mut self, ui: &mut egui::Ui) {
        let (icon, label) = if self.is_recording() {
            (icons::RECORD, "Volver a la grabación")
        } else {
            (icons::PLUS, "Nueva grabación")
        };
        if ui
            .add(
                ActionButton::new(ButtonKind::Primary, label)
                    .icon(icon)
                    .stretch(),
            )
            .clicked()
        {
            self.open_recorder();
        }
        ui.add_space(SPACE_12);
        self.search_field(ui);
        ui.add_space(SPACE_8);
        if !self.recordings.is_empty() {
            self.filter_menu(ui);
        }

        egui::TopBottomPanel::bottom("library_footer")
            .frame(egui::Frame::none().inner_margin(egui::Margin {
                top: SPACE_8,
                ..Default::default()
            }))
            .show_separator_line(true)
            .show_inside(ui, |ui| {
                if components::nav_item(ui, icons::GEAR, "Ajustes", false).clicked() {
                    self.shell_view = ShellView::Settings;
                    self.cancel_rename();
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_source("library_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.library_list(ui));
            });
    }

    fn search_field(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui);
        let id = egui::Id::new(SEARCH_FIELD_ID);
        let focused = ui.memory(|m| m.has_focus(id));
        let stroke = if focused {
            Stroke::new(FOCUS_WIDTH, p.focus)
        } else {
            Stroke::new(BORDER_WIDTH, p.border_strong)
        };
        egui::Frame::none()
            .fill(p.surface)
            .stroke(stroke)
            .rounding(RADIUS)
            .inner_margin(egui::Margin::symmetric(SPACE_8, SPACE_4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(icon(icons::MAGNIFYING_GLASS).color(p.text_secondary));
                    // Right-to-left: the trailing hint/clear button is placed first so the
                    // text field takes exactly the remaining width (never widens the panel).
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.library_query.is_empty() {
                            ui.label(meta(ui, "Ctrl+K"));
                        } else if components::ghost_icon_button(ui, icons::X, "Borrar búsqueda")
                            .clicked()
                        {
                            self.library_query.clear();
                        }
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut self.library_query)
                                .id(id)
                                .frame(false)
                                .hint_text("Buscar grabaciones…")
                                .desired_width(ui.available_width()),
                        );
                        if self.focus_search_pending {
                            field.request_focus();
                            self.focus_search_pending = false;
                        }
                        if field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            self.library_query.clear();
                        }
                    });
                });
            });
    }

    fn filter_menu(&mut self, ui: &mut egui::Ui) {
        let mut options = vec![
            (RecordingFilter::All, "Todas".to_string()),
            (RecordingFilter::Favorites, "Favoritas".to_string()),
        ];
        options.extend(
            self.recording_categories
                .iter()
                .map(|c| (RecordingFilter::Category(c.clone()), c.clone())),
        );
        let current = options
            .iter()
            .find(|(f, _)| *f == self.recording_filter)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| "Todas".to_string());

        components::menu_button(
            ui,
            icons::FUNNEL,
            &format!("Mostrar: {}", current),
            "Filtrar por favoritas o categoría",
            |ui| {
                for (filter, label) in options {
                    let selected = self.recording_filter == filter;
                    let glyph = if selected {
                        icons::CHECK
                    } else {
                        icons::DOT_OUTLINE
                    };
                    if components::menu_item(ui, glyph, &label).clicked() {
                        self.recording_filter = filter;
                        ui.close_menu();
                    }
                }
            },
        );
    }

    fn library_list(&mut self, ui: &mut egui::Ui) {
        if self.recordings.is_empty() {
            ui.add_space(SPACE_16);
            ui.label(meta(ui, "Todavía no hay grabaciones."));
            return;
        }

        let visible: Vec<&RecordingEntry> = self
            .recordings
            .iter()
            .filter(|e| matches_filter(e, &self.recording_filter))
            .filter(|e| matches_query(e, &self.library_query))
            .collect();
        if visible.is_empty() {
            ui.add_space(SPACE_16);
            ui.label(meta(
                ui,
                "Ninguna grabación coincide con la búsqueda o el filtro.",
            ));
            return;
        }

        let today = local_today();
        let fill_star = ui.fonts(|f| {
            f.families()
                .contains(&FontFamily::Name(PHOSPHOR_FILL_FAMILY.into()))
        });
        let mut actions = Vec::new();
        let mut toggled_group = None;
        for (group, indices) in group_entries(&visible, today) {
            let collapsed = self.collapsed_groups.contains(&group);
            if group_header(ui, group, indices.len(), collapsed).clicked() {
                toggled_group = Some(group);
            }
            if collapsed {
                continue;
            }
            for index in indices {
                let entry = visible[index];
                let selected = !self.show_recorder && self.selected_recording_id == Some(entry.id);
                library_row(ui, entry, selected, today, fill_star, &mut actions);
            }
            ui.add_space(SPACE_8);
        }

        if let Some(group) = toggled_group {
            if !self.collapsed_groups.remove(&group) {
                self.collapsed_groups.insert(group);
            }
        }
        for action in actions {
            self.apply_recording_action(action);
        }
    }

    pub(super) fn show_settings_nav(&mut self, ui: &mut egui::Ui) {
        if ui
            .add(
                ActionButton::new(ButtonKind::Secondary, "Volver a grabaciones")
                    .icon(icons::ARROW_LEFT)
                    .stretch(),
            )
            .clicked()
        {
            self.shell_view = ShellView::Library;
        }
        ui.add_space(SPACE_24);
        ui.label(meta(ui, "AJUSTES").strong());
        ui.add_space(SPACE_8);
        for (section, label, glyph) in [
            (SettingsSection::Audio, "Audio", icons::MICROPHONE),
            (
                SettingsSection::Transcription,
                "Transcripción",
                icons::FILE_TEXT,
            ),
            (SettingsSection::Ollama, "IA (Ollama)", icons::SPARKLE),
            (SettingsSection::Summaries, "Resúmenes", icons::STACK),
            (SettingsSection::Prompts, "Prompts", icons::TERMINAL_WINDOW),
            (SettingsSection::System, "Sistema", icons::GEAR),
        ] {
            let selected = self.settings_section == section;
            if components::nav_item(ui, glyph, label, selected).clicked() {
                self.settings_section = section;
                self.library_open_narrow = false;
            }
        }
    }

    pub(super) fn apply_recording_action(&mut self, action: RecordingAction) {
        match action {
            RecordingAction::Select(id) => self.select_recording(Some(id)),
            RecordingAction::StartRename { id, current } => {
                self.select_recording(Some(id));
                self.editing_recording_id = Some(id);
                self.rename_buffer = current;
                self.rename_focus_pending = true;
            }
            RecordingAction::CancelRename => self.cancel_rename(),
            RecordingAction::SaveRename { id } => {
                let title = std::mem::take(&mut self.rename_buffer);
                self.cancel_rename();
                self.persist_recording_change("renombrar la grabación", |db| {
                    db.update_recording_title(id, Some(&title))
                });
            }
            RecordingAction::ToggleFavorite { id, favorite } => {
                self.persist_recording_change("actualizar favorita", |db| {
                    db.set_recording_favorite(id, favorite)
                });
            }
            RecordingAction::SetCategory { id, category } => {
                self.persist_recording_change("asignar la categoría", |db| {
                    db.set_recording_category(id, category.as_deref())
                });
            }
            RecordingAction::RequestDelete(id) => self.pending_delete = Some(id),
        }
    }

    pub(super) fn cancel_rename(&mut self) {
        self.editing_recording_id = None;
        self.rename_buffer.clear();
        self.rename_focus_pending = false;
    }

    /// Runs a DB mutation, logs failures without panicking and refreshes the list.
    fn persist_recording_change(
        &mut self,
        what: &str,
        op: impl FnOnce(&Database) -> rusqlite::Result<()>,
    ) {
        match &self.db {
            Some(db) => {
                if let Err(e) = op(db) {
                    eprintln!("[db] Error al {}: {}", what, e);
                }
            }
            None => eprintln!("[db] Sin base de datos: no se pudo {}", what),
        }
        self.reload_recordings();
    }
}

/// Collapsible "Hoy (3)" header.
fn group_header(
    ui: &mut egui::Ui,
    group: DateGroup,
    count: usize,
    collapsed: bool,
) -> egui::Response {
    let caret = if collapsed {
        icons::CARET_RIGHT
    } else {
        icons::CARET_DOWN
    };
    let label = format!("{} ({})", group.label(), count);
    let tooltip = if collapsed {
        "Mostrar grupo"
    } else {
        "Ocultar grupo"
    };
    ui.add(
        ActionButton::new(ButtonKind::Ghost, &label)
            .icon(caret)
            .tooltip(tooltip)
            .full_width(),
    )
}

/// Phosphor icon for a recording, chosen by its category.
pub(super) fn category_icon(category: Option<&str>) -> &'static str {
    match category {
        Some(c) if same_category(c, "Trabajo") => icons::BRIEFCASE,
        Some(c) if same_category(c, "Clase") => icons::GRADUATION_CAP,
        Some(c) if same_category(c, "Reunión") => icons::USERS,
        Some(c) if same_category(c, "Personal") => icons::USER,
        Some(_) => icons::TAG,
        None => icons::MICROPHONE,
    }
}

/// One 64 pt library row: icon, title, "duration · category · time" and favourite star.
/// Click selects; right click opens the row menu.
fn library_row(
    ui: &mut egui::Ui,
    entry: &RecordingEntry,
    selected: bool,
    today: chrono::NaiveDate,
    fill_star: bool,
    actions: &mut Vec<RecordingAction>,
) {
    let p = palette(ui);
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, ROW_HEIGHT), Sense::click());
    let title = display_title(entry);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, selected, title)
    });

    if ui.is_rect_visible(rect) {
        let hovered = ui.rect_contains_pointer(rect);
        let fill = if selected {
            p.selection
        } else if response.is_pointer_button_down_on() {
            p.surface_pressed
        } else if hovered {
            p.surface_hover
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, RADIUS, fill);
        if selected {
            let bar = Rect::from_min_size(
                rect.left_top() + Vec2::new(0.0, SPACE_12),
                Vec2::new(SPACE_4, rect.height() - SPACE_24),
            );
            ui.painter().rect_filled(bar, SPACE_4 / 2.0, p.focus);
        }
        components::paint_focus_ring(ui, &response, rect);

        let icon_center = egui::pos2(rect.left() + SPACE_24, rect.center().y);
        ui.painter().text(
            icon_center,
            egui::Align2::CENTER_CENTER,
            category_icon(entry.category.as_deref()),
            FontId::proportional(ICON_SIZE),
            p.text_secondary,
        );

        let text_left = rect.left() + SPACE_24 + SPACE_24;
        let text_width = rect.right() - text_left - MIN_TARGET - SPACE_8;
        components::paint_text_clipped(
            ui,
            egui::pos2(text_left, rect.top() + ROW_HEIGHT * 0.34),
            title,
            FontId::proportional(FONT_BODY),
            p.text,
            text_width,
        );
        let mut meta_line = entry.duration_display();
        if let Some(category) = entry.category.as_deref() {
            meta_line.push_str(" · ");
            meta_line.push_str(category);
        }
        meta_line.push_str(" · ");
        meta_line.push_str(&row_time_label(&entry.created_at, today));
        components::paint_text_clipped(
            ui,
            egui::pos2(text_left, rect.top() + ROW_HEIGHT * 0.68),
            &meta_line,
            FontId::proportional(FONT_META),
            p.text_secondary,
            text_width,
        );

        if entry.is_favorite || hovered || selected {
            let star_rect = Rect::from_center_size(
                egui::pos2(rect.right() - MIN_TARGET / 2.0 - SPACE_4, rect.center().y),
                Vec2::splat(MIN_TARGET),
            );
            let star = favorite_button(entry.is_favorite, fill_star, p);
            // A child ui (not `ui.put`) so the parent cursor is not moved back up.
            let mut child = ui.child_ui_with_id_source(
                star_rect,
                egui::Layout::left_to_right(egui::Align::Center),
                ("favorite_star", entry.id),
            );
            if child.add(star).clicked() {
                actions.push(RecordingAction::ToggleFavorite {
                    id: entry.id,
                    favorite: !entry.is_favorite,
                });
            }
        }
    }

    let response = components::clickable(response).on_hover_text(title);
    if response.clicked() {
        actions.push(RecordingAction::Select(entry.id));
    }
    response.context_menu(|ui| {
        if components::menu_item(ui, icons::PENCIL_SIMPLE, "Renombrar").clicked() {
            actions.push(RecordingAction::StartRename {
                id: entry.id,
                current: title.to_string(),
            });
            ui.close_menu();
        }
        let (glyph, label) = if entry.is_favorite {
            (icons::STAR, "Quitar de favoritas")
        } else {
            (icons::STAR, "Marcar como favorita")
        };
        if components::menu_item(ui, glyph, label).clicked() {
            actions.push(RecordingAction::ToggleFavorite {
                id: entry.id,
                favorite: !entry.is_favorite,
            });
            ui.close_menu();
        }
        ui.separator();
        if components::danger_menu_item(ui, icons::TRASH, "Eliminar…").clicked() {
            actions.push(RecordingAction::RequestDelete(entry.id));
            ui.close_menu();
        }
    });
}

/// Favourite toggle: filled amber star when favourite, outline otherwise.
pub(super) fn favorite_button(
    is_favorite: bool,
    fill_available: bool,
    p: &Palette,
) -> ActionButton<'static> {
    let tooltip = if is_favorite {
        "Quitar de favoritas"
    } else {
        "Marcar como favorita"
    };
    let button = ActionButton::new(ButtonKind::Ghost, "").tooltip(tooltip);
    if is_favorite && fill_available {
        button
            .icon(egui_phosphor::fill::STAR)
            .icon_family(FontFamily::Name(PHOSPHOR_FILL_FAMILY.into()))
            .icon_color(p.warning)
    } else if is_favorite {
        button.icon(icons::STAR).icon_color(p.warning)
    } else {
        button.icon(icons::STAR)
    }
}
