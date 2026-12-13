//! Downloadable models in the UI: the catalog lists of Ajustes > Transcripción and
//! Ajustes > IA, the download controls of the assistant, and the per-frame bookkeeping
//! (finished downloads, choosing a model when there was none).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui;
use egui_phosphor::regular as icons;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::theme::*;
use super::App;
use crate::health::format_bytes;
use crate::models::catalog::{self, CatalogModel, ModelKind};
use crate::models::{MachineProfile, ModelState};
use crate::speech::SpeechRecognizer;

/// UI state of the model lists.
#[derive(Default)]
pub(super) struct ModelsUi {
    /// Model whose deletion waits for confirmation.
    confirm_remove: Option<&'static str>,
    /// Result of the last deletion (`true` = error).
    removed: Option<(String, bool)>,
}

/// What a click in a model row asks for.
enum RowAction {
    Download(&'static CatalogModel),
    Cancel(&'static CatalogModel),
    Use(PathBuf),
    AskRemove(&'static CatalogModel),
    Remove(&'static CatalogModel),
    KeepIt,
    OpenFolder,
}

/// Detects the machine on a worker thread (it may run `nvidia-smi` and start the GPU
/// backend); the slot stays `None` until then.
pub(super) fn detect_machine_in_background(
    ctx: &egui::Context,
) -> Arc<Mutex<Option<MachineProfile>>> {
    let slot = Arc::new(Mutex::new(None));
    let (filled, repaint) = (slot.clone(), ctx.clone());
    let spawned = std::thread::Builder::new()
        .name("machine-profile".into())
        .spawn(move || {
            let profile = MachineProfile::detect();
            if let Ok(mut s) = filled.lock() {
                *s = Some(profile);
            }
            repaint.request_repaint();
        });
    if let Err(e) = spawned {
        eprintln!("[models] no se pudo detectar el equipo: {e}");
    }
    slot
}

/// "Descargar (574 MB)" or "Continuar (quedan 300 MB)".
fn download_label(model: &CatalogModel, state: &ModelState) -> String {
    match state {
        ModelState::Paused { done, total } => format!(
            "Continuar descarga (quedan {})",
            format_bytes(total.saturating_sub(*done))
        ),
        _ => format!("Descargar ({})", format_bytes(model.bytes)),
    }
}

impl App {
    /// Collects finished downloads. A speech model that finished while the chosen one
    /// is missing becomes the one in use.
    pub(super) fn poll_models(&mut self) {
        for (model, path) in self.models.poll() {
            // Also when it is the path waiting for it (saved so it survives a restart).
            let awaited = Path::new(&self.settings.whisper_model) == path;
            if model.kind() == ModelKind::Speech && (awaited || !self.speech.model_available()) {
                self.use_speech_model(&path);
            }
        }
    }

    pub(super) fn machine_profile(&self) -> Option<MachineProfile> {
        self.machine.lock().ok().and_then(|m| m.clone())
    }

    /// The model of `kind` that suits this computer (the catalog default until the
    /// machine is known).
    pub(super) fn recommended_model(&self, kind: ModelKind) -> &'static CatalogModel {
        self.machine_profile()
            .map_or_else(|| catalog::recommended(kind), |m| m.recommend(kind))
    }

    /// Makes `path` the speech model now (saved settings, engine pointed at it).
    pub(super) fn use_speech_model(&mut self, path: &Path) {
        self.settings.whisper_model = path.to_string_lossy().into_owned();
        if let Some(draft) = self.sx.draft.as_mut() {
            // Only when the person did not pick another model in the open draft.
            if draft.settings.whisper_model == draft.baseline.whisper_model {
                draft.settings.whisper_model = self.settings.whisper_model.clone();
                draft.baseline.whisper_model = self.settings.whisper_model.clone();
            }
        }
        self.speech.configure(path, self.settings.whisper_use_gpu);
        if let Err(e) = self.settings.save() {
            eprintln!("[models] no se pudo guardar el modelo elegido: {e:#}");
        }
    }

    /// The catalog of `kind` as rows with their state and actions. `chosen` is the
    /// speech model path in the settings draft; returns a path when «Usar» was pressed.
    pub(super) fn model_catalog_list(
        &mut self,
        ui: &mut egui::Ui,
        kind: ModelKind,
        chosen: Option<&str>,
    ) -> Option<PathBuf> {
        let recommended = self.recommended_model(kind);
        let recording = self.is_recording();
        let mut action = None;
        let models: Vec<&'static CatalogModel> = catalog::of_kind(kind)
            .filter(|m| m.listed() || self.models.installed_path(m).is_some())
            .collect();
        for (i, model) in models.iter().enumerate() {
            if i > 0 {
                ui.add_space(SPACE_8);
                ui.separator();
                ui.add_space(SPACE_8);
            }
            let state = self.models.state(model);
            let in_use = matches!(&state, ModelState::Installed(path)
                if chosen.is_some_and(|c| Path::new(c) == path));
            if let Some(a) =
                self.model_row(ui, model, &state, in_use, *model == recommended, recording)
            {
                action = Some(a);
            }
        }
        if kind == ModelKind::Speech {
            let others = self.models.store().other_speech_files();
            if !others.is_empty() {
                ui.add_space(SPACE_12);
                ui.separator();
                ui.add_space(SPACE_8);
                ui.label(body_secondary(ui, "Otros modelos en la carpeta"));
                for path in others {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let in_use = chosen.is_some_and(|c| Path::new(c) == path);
                    ui.horizontal(|ui| {
                        let style = IconTextStyle::body(ui.visuals().text_color())
                            .icon_color(palette(ui).text_secondary);
                        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
                        let (family, quant) = crate::model_catalog::describe_model_file(&name);
                        let label = match quant {
                            Some(q) => format!("{family} · {q} · {}", format_bytes(size)),
                            None => format!("{family} · {}", format_bytes(size)),
                        };
                        components::icon_text(ui, icons::FILE, &label, style)
                            .on_hover_text(path.display().to_string());
                        if in_use {
                            components::status_badge(ui, "En uso", palette(ui).action);
                        } else if components::secondary_button(ui, Some(icons::CHECK), "Usar")
                            .clicked()
                        {
                            action = Some(RowAction::Use(path.clone()));
                        }
                    });
                }
            }
        }
        ui.add_space(SPACE_12);
        ui.separator();
        ui.add_space(SPACE_8);
        ui.horizontal(|ui| {
            let folder = self.models.store().dir().display().to_string();
            let free = self
                .models
                .free_bytes()
                .map_or_else(String::new, |f| format!(" · {} libres", format_bytes(f)));
            ui.label(meta(ui, format!("Carpeta de modelos{free}")))
                .on_hover_text(folder);
            if components::ghost_button(ui, Some(icons::FOLDER_OPEN), "Abrir carpeta").clicked() {
                action = Some(RowAction::OpenFolder);
            }
        });
        if let Some((text, error)) = &self.mx.removed {
            ui.add_space(SPACE_8);
            let kind = if *error {
                NoticeKind::Error
            } else {
                NoticeKind::Info
            };
            components::callout(ui, kind, text);
        }
        self.apply_row_action(ui.ctx(), action)
    }

    fn apply_row_action(
        &mut self,
        ctx: &egui::Context,
        action: Option<RowAction>,
    ) -> Option<PathBuf> {
        match action? {
            RowAction::Download(model) => {
                self.mx.removed = None;
                self.models.start(model);
            }
            RowAction::Cancel(model) => self.models.cancel(model),
            RowAction::Use(path) => return Some(path),
            RowAction::AskRemove(model) => self.mx.confirm_remove = Some(model.id),
            RowAction::KeepIt => self.mx.confirm_remove = None,
            RowAction::Remove(model) => {
                self.mx.confirm_remove = None;
                self.mx.removed = Some(match self.models.remove(model) {
                    Ok(()) => (format!("«{}» se ha eliminado.", model.name), false),
                    Err(e) => {
                        eprintln!("[models] no se pudo eliminar {}: {e}", model.file);
                        (format!("No se pudo eliminar «{}».", model.name), true)
                    }
                });
            }
            RowAction::OpenFolder => {
                self.apply_fix(crate::health::FixAction::OpenModelsFolder, ctx)
            }
        }
        None
    }

    /// One catalog model: name, badges, description, size and license, progress and
    /// buttons (or the deletion confirmation).
    fn model_row(
        &self,
        ui: &mut egui::Ui,
        model: &'static CatalogModel,
        state: &ModelState,
        in_use: bool,
        recommended: bool,
        recording: bool,
    ) -> Option<RowAction> {
        let p = palette(ui);
        let mut action = None;
        ui.horizontal(|ui| {
            ui.label(section(model.name));
            if recommended {
                components::status_badge(ui, "Recomendado para tu equipo", p.action);
            }
            let (label, color) = match state {
                ModelState::Installed(_) if in_use => ("En uso".to_string(), p.action),
                ModelState::Installed(_) => ("Instalado".to_string(), p.info),
                ModelState::Downloading(progress) => {
                    (format!("Descargando {} %", progress.percent()), p.info)
                }
                ModelState::Paused { .. } => ("Descarga en pausa".to_string(), p.warning),
                ModelState::NotDownloaded => ("No descargado".to_string(), p.text_secondary),
            };
            components::status_badge(ui, &label, color);
        });
        ui.add(egui::Label::new(body_secondary(ui, model.about)).wrap(true));
        ui.label(meta(
            ui,
            format!(
                "{} · Licencia {} · {}",
                format_bytes(model.bytes),
                model.license_label(),
                model.repo
            ),
        ));
        if model.kind() == ModelKind::Text {
            ui.label(meta(ui, "Se usará cuando la IA integrada esté lista."));
        }
        if let ModelState::Downloading(progress) = state {
            ui.add_space(SPACE_8);
            components::progress_bar(ui, progress.percent(), p.action, &progress.detail());
        }
        if let Some(error) = self.models.error(model) {
            ui.add_space(SPACE_8);
            components::callout(ui, NoticeKind::Error, &error.message());
        }
        ui.add_space(SPACE_8);
        if self.mx.confirm_remove == Some(model.id) {
            components::callout(
                ui,
                NoticeKind::Warning,
                &format!(
                    "¿Eliminar «{}»? Se borrará el archivo ({}) de tu equipo y tendrás que \
                     descargarlo otra vez para usarlo.",
                    model.name,
                    format_bytes(model.bytes)
                ),
            );
            ui.add_space(SPACE_8);
            ui.horizontal(|ui| {
                if components::danger_button(ui, Some(icons::TRASH), "Eliminar").clicked() {
                    action = Some(RowAction::Remove(model));
                }
                if components::secondary_button(ui, None, "Cancelar").clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    action = Some(RowAction::KeepIt);
                }
            });
            return action;
        }
        ui.horizontal_wrapped(|ui| match state {
            ModelState::Downloading(_) => {
                if components::secondary_button(ui, Some(icons::X), "Cancelar").clicked() {
                    action = Some(RowAction::Cancel(model));
                }
            }
            ModelState::Installed(path) => {
                if model.kind() == ModelKind::Speech && !in_use {
                    let tip = if recording {
                        "No disponible mientras grabas"
                    } else {
                        "Usar este modelo para pasar la voz a texto"
                    };
                    if ui
                        .add(
                            ActionButton::new(ButtonKind::Secondary, "Usar")
                                .icon(icons::CHECK)
                                .enabled(!recording)
                                .tooltip(tip),
                        )
                        .clicked()
                    {
                        action = Some(RowAction::Use(path.clone()));
                    }
                }
                let tip = if in_use {
                    "Elige otro modelo antes de eliminar este"
                } else {
                    "Borra el archivo del modelo de tu equipo"
                };
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Ghost, "Eliminar")
                            .icon(icons::TRASH)
                            .enabled(!in_use)
                            .tooltip(tip),
                    )
                    .clicked()
                {
                    action = Some(RowAction::AskRemove(model));
                }
            }
            ModelState::Paused { .. } | ModelState::NotDownloaded => {
                if !model.listed() {
                    return;
                }
                let label = download_label(model, state);
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, &label)
                            .icon(icons::DOWNLOAD_SIMPLE)
                            .tooltip("Se descarga de Hugging Face y se comprueba al terminar"),
                    )
                    .clicked()
                {
                    action = Some(RowAction::Download(model));
                }
                if matches!(state, ModelState::Paused { .. })
                    && ui
                        .add(
                            ActionButton::new(ButtonKind::Ghost, "Descartar")
                                .icon(icons::TRASH)
                                .tooltip("Borra la parte ya descargada"),
                        )
                        .clicked()
                {
                    action = Some(RowAction::Remove(model));
                }
            }
        });
        action
    }

    /// The assistant's download block for the recommended speech model. Returns whether
    /// a speech model is usable or on its way (then «Siguiente» is the main action).
    pub(super) fn onboarding_model_block(&mut self, ui: &mut egui::Ui) -> bool {
        let p = palette(ui);
        let model = self.recommended_model(ModelKind::Speech);
        let state = self.models.state(model);
        if let Some(machine) = self.machine_profile() {
            ui.label(meta(ui, format!("Tu equipo: {}", machine.summary())));
            ui.add_space(SPACE_8);
        }
        let mut action = None;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(section(model.name));
                components::status_badge(ui, "Recomendado para tu equipo", p.action);
            });
            ui.add(egui::Label::new(body_secondary(ui, model.about)).wrap(true));
            ui.label(meta(
                ui,
                format!(
                    "{} · Licencia {} · se descarga de Hugging Face",
                    format_bytes(model.bytes),
                    model.license_label()
                ),
            ));
            ui.add_space(SPACE_12);
            match &state {
                ModelState::Installed(_) => {
                    components::icon_text(
                        ui,
                        icons::CHECK_CIRCLE,
                        "Descargado y listo para usar.",
                        IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action),
                    );
                }
                ModelState::Downloading(progress) => {
                    components::progress_bar(ui, progress.percent(), p.action, &progress.detail());
                    ui.add_space(SPACE_8);
                    ui.horizontal(|ui| {
                        if components::secondary_button(ui, Some(icons::X), "Cancelar").clicked() {
                            action = Some(RowAction::Cancel(model));
                        }
                    });
                    ui.add_space(SPACE_4);
                    ui.label(meta(
                        ui,
                        "Puedes seguir: la descarga continúa en segundo plano.",
                    ));
                }
                ModelState::Paused { .. } | ModelState::NotDownloaded => {
                    if let Some(error) = self.models.error(model) {
                        components::callout(ui, NoticeKind::Error, &error.message());
                        ui.add_space(SPACE_8);
                    }
                    let label = download_label(model, &state);
                    if components::primary_button(ui, Some(icons::DOWNLOAD_SIMPLE), &label)
                        .clicked()
                    {
                        action = Some(RowAction::Download(model));
                    }
                }
            }
        });
        let other = (!matches!(state, ModelState::Installed(_)) && self.speech.model_available())
            .then(|| self.settings.whisper_model.clone());
        if let Some(path) = &other {
            ui.add_space(SPACE_8);
            let name = Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(catalog::by_file)
                .map_or("otro modelo", |m| m.name);
            components::callout(
                ui,
                NoticeKind::Info,
                &format!(
                    "Ya tienes «{name}» instalado y funciona. El recomendado es más preciso y \
                     rápido, pero no hace falta descargarlo."
                ),
            );
        }
        ui.add_space(SPACE_8);
        let text = if matches!(state, ModelState::Installed(_)) {
            "Puedes elegir otro modelo en Ajustes > Transcripción."
        } else {
            "Sin modelo, Scrivano graba igual y puedes pasar el audio a texto más tarde. \
             Puedes elegir otro modelo en Ajustes > Transcripción."
        };
        ui.label(meta(ui, text));
        self.apply_row_action(ui.ctx(), action);
        matches!(
            self.models.state(model),
            ModelState::Installed(_) | ModelState::Downloading(_)
        ) || self.speech.model_available()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_buttons_say_how_much_is_left() {
        let turbo = catalog::recommended(ModelKind::Speech);
        assert_eq!(
            download_label(turbo, &ModelState::NotDownloaded),
            "Descargar (574 MB)"
        );
        assert_eq!(
            download_label(
                turbo,
                &ModelState::Paused {
                    done: 274_041_195,
                    total: turbo.bytes
                }
            ),
            "Continuar descarga (quedan 300 MB)"
        );
    }
}
