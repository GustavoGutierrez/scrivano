//! "Exportar → Audio (WAV)": the whole audio of a recording as one file (the mix, or one
//! track bit-exact), written next to the recording on a background thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use egui_phosphor::regular as icons;

use super::components::{ActionButton, ButtonKind};
use super::theme::meta;
use super::App;
use crate::capture::audio_export::{
    self, choices, run_export, sanitize_stem, unique_export_path, AudioExport, ExportJob,
};
use crate::capture::TrackKind;
use crate::database::RecordingEntry;
use crate::library_index::display_title;

/// How often the menu label and the progress are refreshed while an export runs.
const PROGRESS_REFRESH: Duration = Duration::from_millis(250);

/// An export running on its thread.
pub(super) struct AudioExportRun {
    pub recording_id: i64,
    /// Progress in thousandths (0–1000).
    pub permille: Arc<AtomicU64>,
    pub cancel: Arc<AtomicBool>,
    rx: Receiver<Result<PathBuf, String>>,
}

/// State of the audio export shown in a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportState {
    Idle,
    /// Another recording's audio is being exported.
    Busy,
    /// This recording's audio is being exported (percent done).
    Running(u64),
}

/// What the person picked in the audio part of an export menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AudioMenuPick {
    Export(AudioExport),
    Cancel,
}

/// Percent shown for a progress in thousandths (never 100 before the end).
pub(super) fn percent(permille: u64) -> u64 {
    (permille / 10).min(99)
}

/// Audio exports a recording offers, from the tracks the library knows it has.
pub(super) fn choices_for(tracks: Option<&Vec<TrackKind>>) -> Vec<AudioExport> {
    choices(tracks.map(Vec::as_slice).unwrap_or(&[]))
}

/// The "Audio (WAV)" items of an export menu. Returns what was picked.
pub(super) fn audio_menu_items(
    ui: &mut egui::Ui,
    options: &[AudioExport],
    state: ExportState,
) -> Option<AudioMenuPick> {
    ui.label(meta(
        ui,
        crate::tr!(es: "Audio completo (un archivo)", en: "Full audio (one file)"),
    ));
    let mut picked = None;
    let busy_tip = match state {
        ExportState::Running(p) => Some(crate::trf!(
            es: "Exportando el audio de esta grabación… {p} %",
            en: "Exporting this recording's audio… {p}%"
        )),
        ExportState::Busy => Some(
            crate::tr!(
                es: "Ya se está exportando el audio de otra grabación",
                en: "Another recording's audio is being exported"
            )
            .to_string(),
        ),
        ExportState::Idle => None,
    };
    for option in options {
        let tooltip = busy_tip
            .clone()
            .unwrap_or_else(|| tooltip_of(*option).to_string());
        let clicked = ui
            .add(
                ActionButton::new(ButtonKind::Ghost, option.label())
                    .icon(icons::FILE_AUDIO)
                    .full_width()
                    .enabled(state == ExportState::Idle)
                    .tooltip(&tooltip),
            )
            .clicked();
        if clicked {
            picked = Some(AudioMenuPick::Export(*option));
            ui.close_menu();
        }
    }
    if let ExportState::Running(p) = state {
        let label = crate::trf!(
            es: "Cancelar la exportación ({p} %)",
            en: "Cancel the export ({p}%)"
        );
        if super::components::menu_item(ui, icons::X_CIRCLE, &label).clicked() {
            picked = Some(AudioMenuPick::Cancel);
            ui.close_menu();
        }
    }
    picked
}

fn tooltip_of(option: AudioExport) -> &'static str {
    match option {
        AudioExport::Mix => crate::tr!(
            es: "Las dos pistas juntas, como suenan en el reproductor",
            en: "Both tracks together, as the player plays them"
        ),
        AudioExport::Track(_) => crate::tr!(
            es: "Esta pista sola, sin cambios: las partes se unen tal cual",
            en: "This track alone, unchanged: its parts are joined as they are"
        ),
        AudioExport::Whole => crate::tr!(
            es: "El archivo de audio de la grabación, sin cambios",
            en: "The recording's audio file, unchanged"
        ),
    }
}

impl App {
    /// Audio exports offered for `id`.
    pub(super) fn audio_export_options(&self, id: i64) -> Vec<AudioExport> {
        choices_for(self.recording_tracks.get(&id))
    }

    /// Export state as seen from the menu of recording `id`.
    pub(super) fn audio_export_state(&self, id: i64) -> ExportState {
        match &self.audio_export {
            Some(run) if run.recording_id == id => {
                ExportState::Running(percent(run.permille.load(Ordering::Relaxed)))
            }
            Some(_) => ExportState::Busy,
            None => ExportState::Idle,
        }
    }

    /// Acts on a pick from an export menu.
    pub(super) fn apply_audio_pick(&mut self, id: i64, pick: AudioMenuPick) {
        match pick {
            AudioMenuPick::Export(choice) => {
                if let Some(entry) = self.recordings.iter().find(|r| r.id == id).cloned() {
                    self.start_audio_export(&entry, choice);
                }
            }
            AudioMenuPick::Cancel => {
                if let Some(run) = &self.audio_export {
                    run.cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    /// Starts exporting `choice` of `entry` next to the recording.
    fn start_audio_export(&mut self, entry: &RecordingEntry, choice: AudioExport) {
        if self.audio_export.is_some() {
            return;
        }
        let tracks = match &self.db {
            Some(db) => crate::processing::tracks_of_recording(db, entry.id).unwrap_or_default(),
            None => Vec::new(),
        };
        let folder = Path::new(&entry.filepath)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let stem = sanitize_stem(display_title(entry));
        let out_path = unique_export_path(&folder, &stem, choice.file_suffix(), |p| p.exists());
        let job = ExportJob {
            choice,
            tracks,
            mix_path: crate::recording_folder::mix_path_for_transcript(&entry.filepath),
            out_path,
        };
        let permille = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (thread_permille, thread_cancel) = (Arc::clone(&permille), Arc::clone(&cancel));
        let spawned = std::thread::Builder::new()
            .name("audio-export".into())
            .spawn(move || {
                let mut progress = |done: u64, total: u64| {
                    let value = if total == 0 { 0 } else { done * 1000 / total };
                    thread_permille.store(value, Ordering::Relaxed);
                };
                let result = run_export(&job, &mut progress, &thread_cancel).map_err(|e| {
                    eprintln!("[export] audio: {e}");
                    match e {
                        audio_export::AudioExportError::Io(io) => crate::trf!(
                            es: "no se pudo escribir el archivo ({io})",
                            en: "couldn't write the file ({io})"
                        ),
                        other => other.to_string(),
                    }
                });
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.audio_export = Some(AudioExportRun {
                    recording_id: entry.id,
                    permille,
                    cancel,
                    rx,
                });
                self.show_info(crate::tr!(
                    es: "Exportando el audio… Puedes seguir usando Scrivano; te aviso al terminar.",
                    en: "Exporting the audio… You can keep using Scrivano; you'll be told when \
                         it's done."
                ));
            }
            Err(e) => {
                eprintln!("[export] no se pudo iniciar la exportación de audio: {e}");
                self.show_error(crate::tr!(
                    es: "No se pudo empezar a exportar el audio. Inténtalo de nuevo.",
                    en: "Couldn't start exporting the audio. Please try again."
                ));
            }
        }
    }

    /// Picks up the end of a running export (called every frame).
    pub(super) fn poll_audio_export(&mut self, ctx: &egui::Context) {
        let Some(run) = &self.audio_export else {
            return;
        };
        match run.rx.try_recv() {
            Err(TryRecvError::Empty) => ctx.request_repaint_after(PROGRESS_REFRESH),
            Err(TryRecvError::Disconnected) => {
                self.audio_export = None;
                self.show_error(crate::tr!(
                    es: "La exportación del audio se interrumpió.",
                    en: "The audio export was interrupted."
                ));
            }
            Ok(result) => {
                let cancelled = run.cancel.load(Ordering::Relaxed);
                self.audio_export = None;
                match result {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if let Some(folder) = path.parent() {
                            if let Err(e) =
                                std::process::Command::new("xdg-open").arg(folder).spawn()
                            {
                                eprintln!("[export] no se pudo abrir la carpeta: {e}");
                            }
                        }
                        self.show_info(&crate::trf!(
                            es: "Se exportó el audio: «{name}», junto a la grabación.",
                            en: "Audio exported: \"{name}\", next to the recording."
                        ));
                    }
                    Err(_) if cancelled => self.show_info(crate::tr!(
                        es: "Se canceló la exportación del audio.",
                        en: "The audio export was cancelled."
                    )),
                    Err(message) => self.show_error(&crate::trf!(
                        es: "No se pudo exportar el audio: {message}.",
                        en: "Couldn't export the audio: {message}."
                    )),
                }
            }
        }
    }

    /// Tracks of every recording, for the export menus (refreshed with the library).
    pub(super) fn reload_recording_tracks(&mut self) {
        self.recording_tracks = load_recording_tracks(self.db.as_ref());
    }
}

/// Tracks of every recording from the database (empty on error).
pub(super) fn load_recording_tracks(
    db: Option<&crate::database::Database>,
) -> std::collections::HashMap<i64, Vec<TrackKind>> {
    let Some(db) = db else {
        return Default::default();
    };
    match db.track_kinds_by_recording() {
        Ok(map) => map
            .into_iter()
            .map(|(id, keys)| {
                let kinds = keys.iter().filter_map(|k| TrackKind::from_key(k)).collect();
                (id, kinds)
            })
            .collect(),
        Err(e) => {
            eprintln!("[db] Error leyendo las pistas de las grabaciones: {e}");
            Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_never_reaches_100_before_the_end() {
        assert_eq!(percent(0), 0);
        assert_eq!(percent(455), 45);
        assert_eq!(percent(1000), 99);
    }

    #[test]
    fn recordings_without_known_tracks_offer_the_whole_file() {
        assert_eq!(choices_for(None), vec![AudioExport::Whole]);
        let both = vec![TrackKind::System, TrackKind::Mic];
        assert_eq!(choices_for(Some(&both)).len(), 3);
    }
}
