//! Trash: list of soft-deleted recordings with Restaurar / Eliminar definitivamente /
//! Vaciar papelera, and the confirmation that names every file removed from disk.

use std::path::Path;

use eframe::egui::{self, Align, Key, Layout};
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind};
use super::library::RecordingAction;
use super::theme::*;
use super::App;
use crate::database::{recording_files, RecordingEntry};
use crate::library_index::{display_title, long_date_label};

/// Files listed by name in the confirmation before summarising the rest.
const MAX_LISTED_FILES: usize = 8;

/// How often the automatic emptying of the trash runs while the app is open.
const AUTO_PURGE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60 * 60);

impl App {
    pub(super) fn show_trash_view(&mut self, ui: &mut egui::Ui) {
        let mut actions = Vec::new();
        egui::ScrollArea::vertical()
            .drag_to_scroll(false)
            .id_source("trash_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                ui.horizontal(|ui| {
                    ui.label(title(tr!(es: "Papelera", en: "Trash")));
                    components::help_tip(
                        ui,
                        tr!(
                            es: "Las grabaciones que envías a la papelera se pueden restaurar. Se \
                         borran del disco solo cuando las eliminas aquí o vacías la papelera.",
                            en: "Recordings you move to the trash can be restored. They are only \
                         deleted from disk when you delete them here or empty the trash."
                        ),
                    );
                    if !self.trash_entries.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if components::danger_button(
                                ui,
                                Some(icons::TRASH),
                                tr!(es: "Vaciar papelera", en: "Empty trash"),
                            )
                            .clicked()
                            {
                                actions.push(RecordingAction::RequestPurge(
                                    self.trash_entries.iter().map(|e| e.id).collect(),
                                ));
                            }
                        });
                    }
                });
                ui.add_space(SPACE_4);
                ui.label(body_secondary(
                    ui,
                    tr!(
                        es: "Lo que está en la papelera no aparece en la biblioteca. Puedes \
                     restaurarlo o eliminarlo para siempre.",
                        en: "Items in the trash don't appear in the library. You can restore \
                     them or delete them forever."
                    ),
                ));
                ui.add_space(SPACE_16);

                if self.trash_entries.is_empty() {
                    components::empty_state(
                        ui,
                        icons::TRASH,
                        tr!(es: "La papelera está vacía", en: "The trash is empty"),
                        tr!(
                            es: "Las grabaciones que envíes a la papelera aparecerán aquí.",
                            en: "Recordings you move to the trash will appear here."
                        ),
                    );
                    return;
                }
                for entry in &self.trash_entries {
                    trash_row(ui, entry, &mut actions);
                    ui.add_space(SPACE_8);
                }
            });
        for action in actions {
            self.apply_recording_action(action);
        }
    }

    /// Confirmation before deleting for good. Names the recordings and the files.
    pub(super) fn show_purge_dialog(&mut self, ctx: &egui::Context) {
        let Some(ids) = self.pending_purge.clone() else {
            return;
        };
        let entries: Vec<RecordingEntry> = self
            .trash_entries
            .iter()
            .filter(|e| ids.contains(&e.id))
            .cloned()
            .collect();
        if entries.is_empty() {
            self.pending_purge = None;
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.pending_purge = None;
            return;
        }

        let protected = self.protected_folders();
        let files: Vec<String> = entries
            .iter()
            .flat_map(|e| purge_targets(e, &protected))
            .collect();
        let heading = purge_heading(&entries);
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new(tr!(es: "Eliminar definitivamente", en: "Delete permanently"))
            .id(egui::Id::new("purge_dialog"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(FIELD_MAX_WIDTH + SPACE_32);
                ui.label(body(heading).strong());
                ui.add_space(SPACE_8);
                if files.is_empty() {
                    ui.label(body(tr!(
                        es: "No queda ningún archivo en el disco.",
                        en: "No files are left on disk."
                    )));
                } else {
                    ui.label(body(tr!(
                        es: "Se borrarán estos archivos del disco:",
                        en: "These files will be deleted from disk:"
                    )));
                    for file in files.iter().take(MAX_LISTED_FILES) {
                        ui.label(body(format!("•  {}", file)));
                    }
                    if files.len() > MAX_LISTED_FILES {
                        let count = files.len() - MAX_LISTED_FILES;
                        ui.label(body(trn!(
                            count,
                            es: ["•  y {count} archivo más", "•  y {count} archivos más"],
                            en: ["•  and {count} more file", "•  and {count} more files"]
                        )));
                    }
                }
                ui.label(body(tr!(
                    es: "•  Su texto, resúmenes y marcadores en la biblioteca",
                    en: "•  Their text, summaries and bookmarks in the library"
                )));
                ui.add_space(SPACE_8);
                ui.label(meta(
                    ui,
                    tr!(es: "Esta acción no se puede deshacer.", en: "This can't be undone."),
                ));
                ui.add_space(SPACE_16);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if components::danger_button(
                            ui,
                            Some(icons::TRASH),
                            tr!(es: "Eliminar definitivamente", en: "Delete permanently"),
                        )
                        .clicked()
                        {
                            confirmed = true;
                        }
                        if components::secondary_button(ui, None, tr!(es: "Cancelar", en: "Cancel"))
                            .clicked()
                        {
                            cancelled = true;
                        }
                    });
                });
            });
        if confirmed {
            self.pending_purge = None;
            self.purge_recordings(&entries);
        } else if cancelled {
            self.pending_purge = None;
        }
    }

    /// Deletes the rows first (one transaction each) and only then the files they owned.
    /// "Vaciar la papelera automáticamente" (off by default): deletes for good what has
    /// been in the trash longer than the chosen days. Checked at start and every hour.
    pub(super) fn auto_purge_trash(&mut self) {
        let days = self.settings.trash_retention_days;
        if days == 0 || self.pending_purge.is_some() {
            return;
        }
        if self
            .sx
            .purge_checked
            .is_some_and(|t| t.elapsed() < AUTO_PURGE_INTERVAL)
        {
            return;
        }
        self.sx.purge_checked = Some(std::time::Instant::now());
        let Some(db) = &self.db else {
            return;
        };
        let Ok(trash) = db.list_trash() else {
            return;
        };
        let dated: Vec<(i64, Option<&str>)> = trash
            .iter()
            .map(|e| (e.id, e.deleted_at.as_deref()))
            .collect();
        let now = chrono::Local::now().naive_local();
        let ids = crate::trash_retention::expired(&dated, now, days);
        if ids.is_empty() {
            return;
        }
        let entries: Vec<RecordingEntry> =
            trash.into_iter().filter(|e| ids.contains(&e.id)).collect();
        self.purge_recordings(&entries);
    }

    fn purge_recordings(&mut self, entries: &[RecordingEntry]) {
        let Some(db) = &self.db else {
            self.show_error(tr!(
                es: "No se pudo eliminar: la biblioteca no está disponible.",
                en: "Couldn't delete: the library isn't available."
            ));
            return;
        };
        let protected = self.protected_folders();
        let mut purged = Vec::new();
        let mut db_failed = false;
        let mut undeleted_files = Vec::new();
        for entry in entries {
            match db.delete_permanently(entry.id) {
                Ok(files) => {
                    purged.push(entry.id);
                    // Another row still points at these files: keep them all.
                    if db.is_filepath_in_use(&entry.filepath).unwrap_or(true) {
                        eprintln!(
                            "[trash] archivos compartidos, se conservan: {}",
                            entry.filepath
                        );
                        continue;
                    }
                    let report = crate::recording_folder::remove_recording_files(
                        Path::new(&entry.filepath),
                        &files,
                        &protected,
                    );
                    for (path, e) in report.failed {
                        eprintln!("[trash] No se pudo borrar {}: {}", path.display(), e);
                        undeleted_files.push(file_name(&path));
                    }
                }
                Err(e) => {
                    eprintln!("[trash] Error eliminando {}: {}", entry.id, e);
                    db_failed = true;
                }
            }
        }

        for id in &purged {
            self.summaries_cache.remove(id);
            self.player_sources.remove(id);
        }
        if !purged.is_empty() {
            // Peaks and single-track copies are keyed by path: forget them all (the files
            // of the purged recordings are gone; the others are read again on demand).
            if let Ok(mut peaks) = self.waveform_peaks.lock() {
                peaks.clear();
            }
            if let Ok(mut isolated) = self.isolated_tracks.lock() {
                isolated.clear();
            }
        }
        if self
            .current_playing_id
            .is_some_and(|id| purged.contains(&id))
        {
            self.stop_playback();
        }
        self.reload_recordings();

        if db_failed {
            self.show_error(tr!(
                es: "No se pudo eliminar alguna grabación. Inténtalo de nuevo.",
                en: "Some recordings couldn't be deleted. Please try again."
            ));
        } else if !undeleted_files.is_empty() {
            let files = undeleted_files.join(", ");
            self.show_error(&trf!(
                es: "No se pudieron borrar estos archivos: {files}. Puedes borrarlos a mano desde la \
                 carpeta de grabaciones.",
                en: "These files couldn't be deleted: {files}. You can delete them by hand from the \
                 recordings folder."
            ));
        } else {
            self.show_info(&purged_notice(purged.len()));
        }
    }
}

impl App {
    /// Folders a permanent delete must never remove: the recordings folder and home.
    fn protected_folders(&self) -> Vec<std::path::PathBuf> {
        let mut folders = vec![std::path::PathBuf::from(&self.settings.recordings_folder)];
        folders.extend(dirs::home_dir());
        folders
    }
}

/// What the purge confirmation lists for `entry`: its whole folder (`<name>/`) when it
/// will be deleted as a whole, else each of its files still on disk.
fn purge_targets(entry: &RecordingEntry, protected: &[std::path::PathBuf]) -> Vec<String> {
    let transcript = Path::new(&entry.filepath);
    match crate::recording_folder::removable_folder(transcript, protected) {
        Some(dir) => vec![format!("{}/", file_name(&dir))],
        None => recording_files(&entry.filepath)
            .into_iter()
            .filter(|path| path.exists())
            .map(|path| file_name(&path))
            .collect(),
    }
}

/// One trashed recording: title, when it was trashed, Restaurar and Eliminar.
fn trash_row(ui: &mut egui::Ui, entry: &RecordingEntry, actions: &mut Vec<RecordingAction>) {
    components::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(icon(icons::FILE_AUDIO).color(palette(ui).text_secondary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::GhostDanger,
                            tr!(es: "Eliminar…", en: "Delete…"),
                        )
                        .icon(icons::TRASH)
                        .tooltip(tr!(
                            es: "Eliminar para siempre, con sus archivos",
                            en: "Delete forever, with its files"
                        )),
                    )
                    .clicked()
                {
                    actions.push(RecordingAction::RequestPurge(vec![entry.id]));
                }
                if components::secondary_button(
                    ui,
                    Some(icons::ARROW_U_UP_LEFT),
                    tr!(es: "Restaurar", en: "Restore"),
                )
                .clicked()
                {
                    actions.push(RecordingAction::RestoreFromTrash(vec![entry.id]));
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.add(egui::Label::new(body(display_title(entry))).truncate(true));
                    let trashed = entry
                        .deleted_at
                        .as_deref()
                        .map(long_date_label)
                        .unwrap_or_default();
                    ui.label(meta(
                        ui,
                        trf!(
                            es: "{} · En la papelera desde {}",
                            en: "{} · In the trash since {}",
                            entry.duration_display(),
                            trashed
                        ),
                    ));
                });
            });
        });
    });
}

/// Bold line of the purge confirmation: the title for one recording, the count otherwise.
fn purge_heading(entries: &[RecordingEntry]) -> String {
    match entries {
        [entry] => {
            let title = display_title(entry);
            trf!(
                es: "Se eliminará «{title}» para siempre.",
                en: "\"{title}\" will be deleted forever."
            )
        }
        _ => {
            let count = entries.len();
            trn!(
                count,
                es: ["Se eliminará {count} grabación para siempre.", "Se eliminarán {count} grabaciones para siempre."],
                en: ["{count} recording will be deleted forever.", "{count} recordings will be deleted forever."]
            )
        }
    }
}

/// Notice after deleting for good.
fn purged_notice(count: usize) -> String {
    if count == 1 {
        return tr!(
            es: "Se eliminó la grabación para siempre.",
            en: "The recording was deleted forever."
        )
        .to_string();
    }
    trn!(
        count,
        es: ["Se eliminó {count} grabación para siempre.", "Se eliminaron {count} grabaciones para siempre."],
        en: ["{count} recording was deleted forever.", "{count} recordings were deleted forever."]
    )
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with_lang, Lang};

    #[test]
    fn purged_notice_keeps_spanish_and_translates() {
        assert_eq!(purged_notice(1), "Se eliminó la grabación para siempre.");
        assert_eq!(
            purged_notice(3),
            "Se eliminaron 3 grabaciones para siempre."
        );
        with_lang(Lang::En, || {
            assert_eq!(purged_notice(1), "The recording was deleted forever.");
            assert_eq!(purged_notice(3), "3 recordings were deleted forever.");
        });
    }
}
