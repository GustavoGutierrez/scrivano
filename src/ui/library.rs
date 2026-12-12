//! Left panel: the recordings library (search, filter, date groups, rows) and the
//! settings navigation. Also owns the deferred `RecordingAction`s.

use std::collections::{BTreeSet, HashSet};

use eframe::egui::{self, FontFamily, FontId, Rect, Sense, Vec2};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle};
use super::detail::EXPORT_FORMATS;
use super::theme::*;
use super::{App, LibraryRowsCache, SettingsSection, ShellView, PHOSPHOR_FILL_FAMILY};
use crate::database::{Database, RecordingEntry};
use crate::library_index::{
    apply_click, build_rows, display_title, local_today, matches_query, row_offsets,
    row_time_label, visible_rows, ClickModifiers, DateGroup, LibraryRow, Selection,
};
use crate::recording_filter::{category_options, matches_filter, same_category, RecordingFilter};
use crate::shortcuts::Shortcut;

/// Maximum characters accepted by the rename field.
pub(super) const RECORDING_TITLE_MAX_CHARS: usize = 120;
/// Maximum characters accepted for a custom category.
pub(super) const CATEGORY_MAX_CHARS: usize = 40;

/// Id of the library search field (used to focus it with Ctrl+K).
const SEARCH_FIELD_ID: &str = "library_search";
/// Characters needed before the search also looks inside the transcripts.
const TEXT_SEARCH_MIN_CHARS: usize = 3;
/// Transcript fragments listed for one search.
const TEXT_HITS_LIMIT: usize = 20;

/// User intents collected while rendering and applied afterwards, so rendering never
/// mutates the database while entries are being iterated.
pub(super) enum RecordingAction {
    /// Click on a library row (modifiers decide between open and multi-select).
    RowClick {
        id: i64,
        modifiers: ClickModifiers,
    },
    StartRename {
        id: i64,
        current: String,
    },
    SaveRename {
        id: i64,
    },
    CancelRename,
    ToggleFavorite {
        id: i64,
        favorite: bool,
    },
    SetFavoriteMany {
        ids: Vec<i64>,
        favorite: bool,
    },
    SetCategory {
        id: i64,
        category: Option<String>,
    },
    SetCategoryMany {
        ids: Vec<i64>,
        category: Option<String>,
    },
    Export {
        id: i64,
        format: &'static str,
    },
    GenerateSummary {
        id: i64,
        template: &'static str,
    },
    RegenerateSummaries(i64),
    MoveToTrash(Vec<i64>),
    RestoreFromTrash(Vec<i64>),
    /// Ask for confirmation before deleting for good.
    RequestPurge(Vec<i64>),
    ClearSelection,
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
                // In the footer (not above the list) so rows never move under the
                // pointer while Ctrl/Shift-selecting.
                if self.library_selection.ids.len() > 1 {
                    self.bulk_actions_bar(ui);
                    ui.add_space(SPACE_8);
                }
                self.health_indicator(ui);
                let trash_label = match self.trash_entries.len() {
                    0 => "Papelera".to_string(),
                    n => format!("Papelera ({})", n),
                };
                if components::nav_item(ui, icons::TRASH, &trash_label, self.show_trash).clicked() {
                    self.open_trash();
                }
                if components::nav_item(ui, icons::GEAR, "Ajustes", false).clicked() {
                    self.shell_view = ShellView::Settings;
                    self.cancel_rename();
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| self.library_list(ui));
    }

    /// Shows the trash in the central panel.
    pub(super) fn open_trash(&mut self) {
        self.show_trash = true;
        self.show_recorder = false;
        self.show_health = false;
        self.library_open_narrow = false;
        self.cancel_rename();
    }

    /// "N seleccionadas" with favourite, category and trash actions for all of them.
    fn bulk_actions_bar(&mut self, ui: &mut egui::Ui) {
        let ids: Vec<i64> = self.library_selection.ids.iter().copied().collect();
        let all_favorite = ids
            .iter()
            .all(|id| self.recordings.iter().any(|r| r.id == *id && r.is_favorite));
        let choices = category_options(&self.recording_categories);
        let mut actions = Vec::new();
        let p = palette(ui);
        egui::Frame::none()
            .fill(p.selection)
            .rounding(RADIUS)
            .inner_margin(egui::Margin::symmetric(SPACE_8, SPACE_4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(body(format!("{} seleccionadas", ids.len())));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if components::ghost_icon_button(ui, icons::X, "Quitar la selección")
                            .clicked()
                        {
                            actions.push(RecordingAction::ClearSelection);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    let tooltip = if all_favorite {
                        "Quitar de favoritas"
                    } else {
                        "Marcar como favoritas"
                    };
                    if components::ghost_icon_button(ui, icons::STAR, tooltip).clicked() {
                        actions.push(RecordingAction::SetFavoriteMany {
                            ids: ids.clone(),
                            favorite: !all_favorite,
                        });
                    }
                    components::ghost_menu_button(
                        ui,
                        icons::TAG,
                        "Asignar una categoría a las seleccionadas",
                        |ui| {
                            if let Some(category) = category_choice(ui, None, &choices) {
                                actions.push(RecordingAction::SetCategoryMany {
                                    ids: ids.clone(),
                                    category,
                                });
                            }
                        },
                    );
                    if ui
                        .add(
                            ActionButton::new(ButtonKind::GhostDanger, "")
                                .icon(icons::TRASH)
                                .tooltip("Enviar las seleccionadas a la papelera"),
                        )
                        .clicked()
                    {
                        actions.push(RecordingAction::MoveToTrash(ids.clone()));
                    }
                });
            });
        for action in actions {
            self.apply_recording_action(action);
        }
    }

    fn search_field(&mut self, ui: &mut egui::Ui) {
        let id = egui::Id::new(SEARCH_FIELD_ID);
        let search_keys = self.keymap.label(Shortcut::FocusSearch);
        let field = components::search_field(
            ui,
            id,
            &mut self.library_query,
            "Buscar grabaciones…",
            |ui, query| {
                if query.is_empty() {
                    ui.label(meta(ui, &search_keys));
                } else if components::ghost_icon_button(ui, icons::X, "Borrar búsqueda").clicked()
                {
                    query.clear();
                }
            },
        );
        if self.focus_search_pending {
            field.request_focus();
            self.focus_search_pending = false;
        }
        if field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.library_query.clear();
        }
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

    /// Rebuilds the row model only when its inputs change (recordings, query, filter,
    /// collapsed groups or the day), so 10 000 recordings stay smooth.
    fn refresh_rows_cache(&mut self) {
        let today = local_today();
        let mut collapsed: Vec<DateGroup> = self.collapsed_groups.iter().copied().collect();
        collapsed.sort_by_key(|g| DateGroup::ALL.iter().position(|a| a == g));
        let key = (
            self.recordings_generation,
            self.library_query.clone(),
            self.recording_filter.clone(),
            collapsed,
            today,
        );
        if self
            .library_rows_cache
            .as_ref()
            .is_some_and(|c| c.key == key)
        {
            return;
        }
        // The transcript also counts: recordings whose text matches are shown, and the
        // matching fragments are listed above with a jump to their time.
        let text_hits = if self.library_query.trim().chars().count() >= TEXT_SEARCH_MIN_CHARS {
            self.db
                .as_ref()
                .and_then(|db| {
                    crate::notebook::search::library_matches(
                        db.conn(),
                        &self.library_query,
                        TEXT_HITS_LIMIT,
                    )
                    .ok()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let text_ids: HashSet<i64> = text_hits.iter().map(|h| h.recording_id).collect();
        let item_indices: Vec<usize> = self
            .recordings
            .iter()
            .enumerate()
            .filter(|(_, e)| matches_filter(e, &self.recording_filter))
            .filter(|(_, e)| matches_query(e, &self.library_query) || text_ids.contains(&e.id))
            .map(|(index, _)| index)
            .collect();
        let visible_text: HashSet<i64> = item_indices
            .iter()
            .map(|i| self.recordings[*i].id)
            .collect();
        let text_hits = text_hits
            .into_iter()
            .filter(|h| visible_text.contains(&h.recording_id))
            .collect();
        let visible: Vec<&RecordingEntry> =
            item_indices.iter().map(|i| &self.recordings[*i]).collect();
        let rows = build_rows(&visible, today, &self.collapsed_groups);
        let offsets = row_offsets(&rows, GROUP_HEADER_HEIGHT, ROW_HEIGHT + SPACE_4);
        // Selection order follows the screen: items of open groups, top to bottom.
        let visible_ids = rows
            .iter()
            .filter_map(|row| match row {
                LibraryRow::Item(index) => Some(visible[*index].id),
                LibraryRow::Header { .. } => None,
            })
            .collect();
        self.library_rows_cache = Some(LibraryRowsCache {
            key,
            visible_ids,
            item_indices,
            rows,
            offsets,
            text_hits,
        });
    }

    /// "En el texto": transcript fragments matching the search, with a jump to their time.
    fn text_hits_section(
        &mut self,
        ui: &mut egui::Ui,
        hits: &[crate::notebook::search::LibraryHit],
    ) {
        if hits.is_empty() {
            return;
        }
        let p = palette(ui);
        components::collapsible(
            ui,
            "library_text_hits",
            meta(
                ui,
                format!("En el texto de las grabaciones ({})", hits.len()),
            ),
            true,
            |ui| {
                egui::ScrollArea::vertical()
                    .id_source("library_text_hits_scroll")
                    .max_height(ROW_HEIGHT * 3.0)
                    .show(ui, |ui| {
                        for hit in hits {
                            let title = self
                                .recordings
                                .iter()
                                .find(|r| r.id == hit.recording_id)
                                .map(|r| display_title(r).to_string())
                                .unwrap_or_default();
                            let stamp = crate::transcript_view::format_offset(hit.start_sec);
                            let row = egui::Frame::none()
                                .rounding(RADIUS)
                                .inner_margin(egui::Margin::symmetric(SPACE_8, SPACE_4))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    components::icon_text(
                                        ui,
                                        icons::PLAY,
                                        &format!("{title} · {stamp}"),
                                        IconTextStyle::meta(p.text_secondary),
                                    );
                                    ui.add(egui::Label::new(body(&hit.snippet)).wrap(true));
                                });
                            let response = components::clickable(ui.interact(
                                row.response.rect,
                                egui::Id::new(("text_hit", hit.segment_id)),
                                egui::Sense::click(),
                            ))
                            .on_hover_text("Abrir la grabación en este momento");
                            if response.hovered() {
                                ui.painter().rect_stroke(
                                    row.response.rect,
                                    RADIUS,
                                    egui::Stroke::new(BORDER_WIDTH, p.border_strong),
                                );
                            }
                            components::paint_focus_ring(ui, &response, row.response.rect);
                            if response.clicked() {
                                self.open_text_hit(hit);
                            }
                        }
                    });
            },
        );
        ui.add_space(SPACE_8);
    }

    fn library_list(&mut self, ui: &mut egui::Ui) {
        if self.recordings.is_empty() {
            ui.add_space(SPACE_16);
            ui.label(meta(ui, "Todavía no hay grabaciones."));
            return;
        }
        self.refresh_rows_cache();
        let Some(cache) = self.library_rows_cache.take() else {
            return;
        };
        self.text_hits_section(ui, &cache.text_hits);
        if cache.rows.is_empty() {
            ui.add_space(SPACE_16);
            ui.label(meta(
                ui,
                "Ninguna grabación coincide con la búsqueda o el filtro.",
            ));
            self.library_rows_cache = Some(cache);
            return;
        }

        let today = local_today();
        let fill_star = ui.fonts(|f| {
            f.families()
                .contains(&FontFamily::Name(PHOSPHOR_FILL_FAMILY.into()))
        });
        let choices = category_options(&self.recording_categories);
        let detail_id = (!self.show_recorder && !self.show_trash)
            .then_some(self.selected_recording_id)
            .flatten();
        let mut actions = Vec::new();
        let mut toggled_group = None;
        let total_height = cache.offsets.last().copied().unwrap_or(0.0);

        egui::ScrollArea::vertical()
            .id_source("library_scroll")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                ui.set_min_height(total_height);
                let origin = ui.max_rect().min;
                let width = ui.available_width();
                for index in visible_rows(&cache.offsets, viewport.min.y, viewport.max.y) {
                    let top = cache.offsets[index];
                    let height = cache.offsets[index + 1] - top;
                    let rect =
                        Rect::from_min_size(origin + Vec2::new(0.0, top), Vec2::new(width, height));
                    match cache.rows[index] {
                        LibraryRow::Header {
                            group,
                            count,
                            collapsed,
                        } => {
                            let mut child = ui.child_ui_with_id_source(
                                rect,
                                egui::Layout::top_down(egui::Align::Min),
                                ("library_group", group.label()),
                            );
                            child.add_space(height - MIN_TARGET);
                            if group_header(&mut child, group, count, collapsed).clicked() {
                                toggled_group = Some(group);
                            }
                        }
                        LibraryRow::Item(item) => {
                            let Some(entry) = cache
                                .item_indices
                                .get(item)
                                .and_then(|index| self.recordings.get(*index))
                            else {
                                continue;
                            };
                            // With a multi-selection only its members are highlighted, so
                            // the highlight always matches "N seleccionadas".
                            let multi = self.library_selection.ids.len() > 1;
                            let selected = self.library_selection.ids.contains(&entry.id)
                                || (!multi && detail_id == Some(entry.id));
                            let mut child = ui.child_ui_with_id_source(
                                rect,
                                egui::Layout::top_down(egui::Align::Min),
                                ("library_row", entry.id),
                            );
                            library_row(
                                &mut child,
                                entry,
                                &RowContext {
                                    selected,
                                    today,
                                    fill_star,
                                    choices: &choices,
                                },
                                &mut actions,
                            );
                        }
                    }
                }
            });

        self.library_rows_cache = Some(cache);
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
            // Asks "Guardar / Descartar / Seguir editando" when something is unsaved.
            self.request_leave_settings(super::settings::Leave::Library);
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
            // Every section edits the same draft: switching keeps unsaved changes.
            if components::nav_item(ui, glyph, label, selected).clicked() {
                self.settings_section = section;
                self.library_open_narrow = false;
            }
        }
    }

    pub(super) fn apply_recording_action(&mut self, action: RecordingAction) {
        match action {
            RecordingAction::RowClick { id, modifiers } => self.row_click(id, modifiers),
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
            RecordingAction::SetFavoriteMany { ids, favorite } => {
                self.persist_recording_change("actualizar favoritas", |db| {
                    ids.iter()
                        .try_for_each(|id| db.set_recording_favorite(*id, favorite))
                });
            }
            RecordingAction::SetCategory { id, category } => {
                self.persist_recording_change("asignar la categoría", |db| {
                    db.set_recording_category(id, category.as_deref())
                });
            }
            RecordingAction::SetCategoryMany { ids, category } => {
                self.persist_recording_change("asignar la categoría", |db| {
                    ids.iter()
                        .try_for_each(|id| db.set_recording_category(*id, category.as_deref()))
                });
            }
            RecordingAction::Export { id, format } => {
                if let Some(entry) = self.recordings.iter().find(|r| r.id == id).cloned() {
                    self.export_recording_transcript(&entry, format);
                }
            }
            RecordingAction::GenerateSummary { id, template } => {
                self.generate_summary_for_recording(id, template)
            }
            RecordingAction::RegenerateSummaries(id) => self.regenerate_summaries(id),
            RecordingAction::MoveToTrash(ids) => self.move_to_trash(&ids),
            RecordingAction::RestoreFromTrash(ids) => self.restore_from_trash(&ids),
            RecordingAction::RequestPurge(ids) => self.pending_purge = Some(ids),
            RecordingAction::ClearSelection => {
                self.library_selection = Selection {
                    ids: self.selected_recording_id.into_iter().collect(),
                    anchor: self.selected_recording_id,
                };
            }
        }
    }

    /// Plain click opens the recording; Ctrl/Shift only change the multi-selection.
    fn row_click(&mut self, id: i64, modifiers: ClickModifiers) {
        let ordered: Vec<i64> = self
            .library_rows_cache
            .as_ref()
            .map(|c| c.visible_ids.clone())
            .unwrap_or_default();
        // The open recording counts as selected when the first Ctrl/Shift click happens.
        let mut current = self.library_selection.clone();
        if current.ids.is_empty() {
            if let Some(open) = self.selected_recording_id {
                current = Selection {
                    ids: BTreeSet::from([open]),
                    anchor: Some(open),
                };
            }
        }
        let next = apply_click(&current, &ordered, id, modifiers);
        if modifiers.ctrl || modifiers.shift {
            self.library_selection = next;
        } else {
            self.select_recording(Some(id));
        }
    }

    /// Soft delete with an undo notice. Files stay on disk until the trash is emptied.
    pub(super) fn move_to_trash(&mut self, ids: &[i64]) {
        if ids.is_empty() {
            return;
        }
        let result = match &self.db {
            Some(db) => db.move_to_trash(ids),
            None => Err(rusqlite::Error::InvalidQuery),
        };
        if let Err(e) = result {
            eprintln!("[db] Error enviando a la papelera {:?}: {}", ids, e);
            self.show_error("No se pudo enviar a la papelera. Inténtalo de nuevo.");
            return;
        }
        let name = match ids {
            [id] => self
                .recordings
                .iter()
                .find(|r| r.id == *id)
                .map(|r| format!("«{}» se envió a la papelera.", display_title(r))),
            _ => None,
        };
        if self.current_playing_id.is_some_and(|id| ids.contains(&id)) {
            self.stop_playback();
        }
        if self
            .selected_recording_id
            .is_some_and(|id| ids.contains(&id))
        {
            self.selected_recording_id = None;
        }
        if self
            .editing_recording_id
            .is_some_and(|id| ids.contains(&id))
        {
            self.cancel_rename();
        }
        self.library_selection = Selection::default();
        self.reload_recordings();
        self.notice_shown_at = None;
        self.notice = Some(super::Notice {
            kind: components::NoticeKind::Info,
            text: name
                .unwrap_or_else(|| format!("Se enviaron {} grabaciones a la papelera.", ids.len())),
            undo_trash: ids.to_vec(),
            open_health: false,
        });
    }

    pub(super) fn restore_from_trash(&mut self, ids: &[i64]) {
        let result = match &self.db {
            Some(db) => db.restore_from_trash(ids),
            None => Err(rusqlite::Error::InvalidQuery),
        };
        match result {
            Ok(()) => {
                self.reload_recordings();
                let text = match ids.len() {
                    1 => "Se restauró la grabación.".to_string(),
                    n => format!("Se restauraron {} grabaciones.", n),
                };
                self.show_info(&text);
            }
            Err(e) => {
                eprintln!("[db] Error restaurando {:?}: {}", ids, e);
                self.show_error("No se pudo restaurar. Inténtalo de nuevo.");
            }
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
                    self.show_error(&format!("No se pudo {}. Inténtalo de nuevo.", what));
                }
            }
            None => {
                eprintln!("[db] Sin base de datos: no se pudo {}", what);
                self.show_error(&format!(
                    "No se pudo {}: la biblioteca no está disponible.",
                    what
                ));
            }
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

/// Per-frame data shared by every library row.
struct RowContext<'a> {
    selected: bool,
    today: chrono::NaiveDate,
    fill_star: bool,
    choices: &'a [String],
}

/// One 64 pt library row: icon, title, "duration · category · time", favourite star and
/// "⋯" menu. Click opens it, Ctrl/Shift+click multi-selects, right click opens the menu.
fn library_row(
    ui: &mut egui::Ui,
    entry: &RecordingEntry,
    ctx: &RowContext<'_>,
    actions: &mut Vec<RecordingAction>,
) {
    let p = palette(ui);
    let selected = ctx.selected;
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

        // "⋯" shows on hover, selection or keyboard focus, and stays while its menu is
        // open (a menu closes when its button is no longer drawn).
        let menu_open_id = egui::Id::new(("row_menu_open", entry.id));
        let menu_was_open = ui.data(|d| d.get_temp::<bool>(menu_open_id).unwrap_or(false));
        let show_menu = hovered || selected || response.has_focus() || menu_was_open;
        let show_star = entry.is_favorite || hovered || selected;
        let trailing = [show_menu, show_star]
            .iter()
            .filter(|shown| **shown)
            .count() as f32;

        let text_left = rect.left() + SPACE_24 + SPACE_24;
        let text_width = rect.right() - text_left - MIN_TARGET * trailing - SPACE_8;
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
        meta_line.push_str(&row_time_label(&entry.created_at, ctx.today));
        components::paint_text_clipped(
            ui,
            egui::pos2(text_left, rect.top() + ROW_HEIGHT * 0.68),
            &meta_line,
            FontId::proportional(FONT_META),
            p.text_secondary,
            text_width,
        );

        let menu_rect = Rect::from_center_size(
            egui::pos2(rect.right() - MIN_TARGET / 2.0 - SPACE_4, rect.center().y),
            Vec2::splat(MIN_TARGET),
        );
        if show_menu {
            let mut menu_ui = ui.child_ui_with_id_source(
                menu_rect,
                egui::Layout::left_to_right(egui::Align::Center),
                ("row_menu", entry.id),
            );
            let (_, open) = components::ghost_menu_button(
                &mut menu_ui,
                icons::DOTS_THREE,
                "Más acciones",
                |ui| {
                    row_menu_contents(ui, entry, ctx.choices, actions);
                },
            );
            ui.data_mut(|d| d.insert_temp(menu_open_id, open));
        }

        if show_star {
            let shift = if show_menu { -MIN_TARGET } else { 0.0 };
            let star_rect = menu_rect.translate(Vec2::new(shift, 0.0));
            let star = favorite_button(entry.is_favorite, ctx.fill_star, p);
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
        let modifiers = ui.input(|i| i.modifiers);
        actions.push(RecordingAction::RowClick {
            id: entry.id,
            modifiers: ClickModifiers {
                ctrl: modifiers.command,
                shift: modifiers.shift,
            },
        });
    }
    response.context_menu(|ui| {
        components::close_menu_on_escape(ui);
        ui.set_min_width(MENU_WIDTH);
        row_menu_contents(ui, entry, ctx.choices, actions);
    });
}

/// Renombrar, favorita, Categoría, Exportar and Enviar a la papelera (row menu and
/// right-click menu share it).
fn row_menu_contents(
    ui: &mut egui::Ui,
    entry: &RecordingEntry,
    choices: &[String],
    actions: &mut Vec<RecordingAction>,
) {
    if components::menu_item(ui, icons::PENCIL_SIMPLE, "Renombrar").clicked() {
        actions.push(RecordingAction::StartRename {
            id: entry.id,
            current: display_title(entry).to_string(),
        });
        ui.close_menu();
    }
    let label = if entry.is_favorite {
        "Quitar de favoritas"
    } else {
        "Fijar como favorita"
    };
    if components::menu_item(ui, icons::STAR, label).clicked() {
        actions.push(RecordingAction::ToggleFavorite {
            id: entry.id,
            favorite: !entry.is_favorite,
        });
        ui.close_menu();
    }
    components::menu_button(
        ui,
        icons::TAG,
        "Categoría",
        "Asignar una categoría",
        |ui| {
            if let Some(category) = category_choice(ui, entry.category.as_deref(), choices) {
                actions.push(RecordingAction::SetCategory {
                    id: entry.id,
                    category,
                });
            }
        },
    );
    components::menu_button(
        ui,
        icons::EXPORT,
        "Exportar",
        "Guardar la transcripción en otro formato",
        |ui| {
            for (format, label) in EXPORT_FORMATS {
                if components::menu_item(ui, icons::FILE_TEXT, label).clicked() {
                    actions.push(RecordingAction::Export {
                        id: entry.id,
                        format,
                    });
                    ui.close_menu();
                }
            }
        },
    );
    ui.separator();
    if components::danger_menu_item(ui, icons::TRASH, "Enviar a la papelera").clicked() {
        actions.push(RecordingAction::MoveToTrash(vec![entry.id]));
        ui.close_menu();
    }
}

/// Category options with a check on `current`. Returns the picked value (`Some(None)`
/// clears it) and closes the menu.
fn category_choice(
    ui: &mut egui::Ui,
    current: Option<&str>,
    choices: &[String],
) -> Option<Option<String>> {
    let check = |selected: bool| {
        if selected {
            icons::CHECK
        } else {
            icons::DOT_OUTLINE
        }
    };
    let mut picked = None;
    if components::menu_item(ui, check(current.is_none()), "Sin categoría").clicked() {
        picked = Some(None);
    }
    for option in choices {
        let selected = current.is_some_and(|c| same_category(c, option));
        if components::menu_item(ui, check(selected), option).clicked() {
            picked = Some(Some(option.clone()));
        }
    }
    if picked.is_some() {
        ui.close_menu();
    }
    picked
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
