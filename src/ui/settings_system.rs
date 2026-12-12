//! Ajustes → Sistema: appearance (theme, scale, motion), tray, keyboard shortcuts,
//! recordings folder, automatic emptying of the trash, backups, assistant and about.
//! Fields edit the shared draft (see `settings.rs`); the backup runs at once.

use std::path::PathBuf;
use std::sync::mpsc;

use eframe::egui::{self, Align, Event, Key, Layout};
use egui_phosphor::regular as icons;

use crate::appearance::ThemeMode;
use crate::audio_devices::AppSettings;
use crate::folder_picker::{self, PickOutcome, PickRequest};
use crate::settings_store;
use crate::shortcuts::{Chord, Keymap, Shortcut};
use crate::trash_retention::{self, RETENTION_CHOICES};
use crate::tray_model::TrayIconMode;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::settings::PickTarget;
use super::theme::*;
use super::App;

impl App {
    pub(super) fn render_system_section(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        appearance_card(ui, &mut draft.settings);
        ui.add_space(SPACE_16);
        self.tray_settings_card(ui, &mut draft.settings);
        ui.add_space(SPACE_16);
        self.shortcuts_card(ui, &mut draft.settings);
        ui.add_space(SPACE_16);
        self.folder_card(ui, &mut draft.settings);
        ui.add_space(SPACE_16);
        self.retention_card(ui, &mut draft.settings);
        self.sx.draft = Some(draft);
        ui.add_space(SPACE_16);
        self.backup_card(ui);
        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::MAGIC_WAND, "Asistente de configuración");
            ui.label(meta(
                ui,
                "Revisa los permisos, prueba el micrófono y elige el idioma paso a paso.",
            ));
            ui.add_space(SPACE_8);
            ui.horizontal_wrapped(|ui| {
                if components::secondary_button(ui, Some(icons::MAGIC_WAND), "Abrir el asistente")
                    .clicked()
                {
                    self.open_onboarding();
                }
                if components::ghost_button(ui, Some(icons::LIFEBUOY), "Estado y ayuda").clicked() {
                    self.open_health(ui.ctx());
                }
            });
        });
        ui.add_space(SPACE_16);
        super::about::render_about_card(ui);
    }

    /// "Bandeja del sistema": when the tray icon shows and what closing the window does
    /// while recording.
    fn tray_settings_card(&mut self, ui: &mut egui::Ui, s: &mut AppSettings) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::TRAY,
                "Bandeja del sistema",
                "Un icono junto al reloj del escritorio para pausar, añadir marcadores o \
                 finalizar sin abrir la ventana. En GNOME necesita la extensión de \
                 indicadores de aplicaciones (viene activada en Ubuntu).",
            );
            if !cfg!(feature = "tray-icon") {
                ui.label(meta(
                    ui,
                    "Esta versión de Scrivano no incluye el icono de la bandeja. Al cerrar la \
                     ventana mientras grabas, se minimiza.",
                ));
                return;
            }
            components::field_label(ui, "Mostrar el icono");
            let options: Vec<(TrayIconMode, &str)> =
                TrayIconMode::ALL.iter().map(|m| (*m, m.label())).collect();
            components::segmented(ui, &mut s.tray_icon_mode, &options);
            ui.add_space(SPACE_12);
            components::field_label_help(
                ui,
                "Al cerrar la ventana mientras grabas",
                "Cerrar la ventana nunca detiene la grabación. Scrivano te pregunta si quieres \
                 seguir grabando en segundo plano o finalizar y salir. Solo se oculta si el \
                 icono de la bandeja se ve; si no, se minimiza para que puedas volver desde la \
                 barra de tareas.",
            );
            let now = if self.hub.snapshot().tray_verified {
                "Ahora mismo se ocultaría: el icono de la bandeja está visible."
            } else {
                "Ahora mismo se minimizaría: no se detecta el icono en la bandeja del sistema."
            };
            ui.label(meta(ui, now));
        });
    }

    /// Shortcut list with "Cambiar" (press the new keys) and "Restablecer".
    fn shortcuts_card(&mut self, ui: &mut egui::Ui, s: &mut AppSettings) {
        let mut keymap = Keymap::from_settings(&s.shortcuts);
        if let Some(action) = self.sx.rebinding {
            if let Some(result) = captured_chord(ui.ctx()) {
                match result {
                    None => self.sx.rebinding = None,
                    Some(chord) => match keymap.rebind(action, chord) {
                        Ok(()) => {
                            s.shortcuts = keymap.overrides();
                            self.sx.rebinding = None;
                            self.sx.binding_error = None;
                        }
                        Err(e) => self.sx.binding_error = Some(e.message()),
                    },
                }
            }
        }
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::KEYBOARD,
                "Atajos de teclado",
                "Funcionan con la ventana de Scrivano activa, nunca mientras escribes en un \
                 campo de texto. La barra espaciadora y las flechas controlan el reproductor.",
            );
            for action in Shortcut::ALL {
                ui.add_space(SPACE_4);
                ui.horizontal(|ui| {
                    ui.label(body(action.label()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let changed = s.shortcuts.contains_key(action.id());
                        if ui
                            .add(
                                ActionButton::new(ButtonKind::Ghost, "")
                                    .icon(icons::ARROW_COUNTER_CLOCKWISE)
                                    .enabled(changed)
                                    .tooltip("Volver al atajo original")
                                    .accessible("Restablecer"),
                            )
                            .clicked()
                        {
                            s.shortcuts.remove(action.id());
                            self.sx.binding_error = None;
                        }
                        let waiting = self.sx.rebinding == Some(action);
                        let label = if waiting {
                            "Pulsa las teclas…"
                        } else {
                            "Cambiar"
                        };
                        if ui
                            .add(
                                ActionButton::new(ButtonKind::Secondary, label)
                                    .tooltip("Pulsa la combinación nueva; Escape cancela"),
                            )
                            .clicked()
                        {
                            self.sx.rebinding = if waiting { None } else { Some(action) };
                            self.sx.binding_error = None;
                        }
                        let p = palette(ui);
                        let style = IconTextStyle::body(ui.visuals().text_color())
                            .icon_color(p.text_secondary);
                        components::icon_text(ui, icons::KEYBOARD, &keymap.label(action), style);
                    });
                });
            }
            if let Some(error) = &self.sx.binding_error {
                ui.add_space(SPACE_8);
                components::callout(ui, NoticeKind::Warning, error);
            }
            ui.add_space(SPACE_12);
            if ui
                .add(
                    ActionButton::new(ButtonKind::Ghost, "Restablecer todos")
                        .icon(icons::ARROW_COUNTER_CLOCKWISE)
                        .enabled(!s.shortcuts.is_empty())
                        .tooltip("Vuelve a los atajos originales"),
                )
                .clicked()
            {
                s.shortcuts.clear();
                self.sx.rebinding = None;
                self.sx.binding_error = None;
            }
        });
    }

    /// Recordings folder: shown, opened, and changed only after a check and a
    /// confirmation. "Elegir carpeta…" opens the desktop's folder chooser; "Escribir
    /// ruta" is the fallback text field. Existing recordings are never moved or deleted.
    fn folder_card(&mut self, ui: &mut egui::Ui, s: &mut AppSettings) {
        let recording = self.is_recording();
        let picking = self.sx.picker.is_some();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::FOLDER,
                "Carpeta de grabaciones",
                "Donde se guarda el audio de las grabaciones nuevas.",
            );
            ui.label(body(&s.recordings_folder));
            ui.add_space(SPACE_8);
            let confirming = self.sx.folder_confirm.is_some();
            ui.horizontal_wrapped(|ui| {
                if !confirming
                    && ui
                        .add(
                            ActionButton::new(ButtonKind::Primary, "Elegir carpeta…")
                                .icon(icons::FOLDER_SIMPLE_PLUS)
                                .enabled(!recording && !picking)
                                .tooltip(change_tooltip(recording)),
                        )
                        .clicked()
                {
                    self.open_folder_picker(
                        ui.ctx(),
                        PickTarget::RecordingsFolder,
                        &s.recordings_folder,
                    );
                }
                if components::secondary_button(ui, Some(icons::FOLDER_OPEN), "Abrir carpeta")
                    .clicked()
                {
                    crate::system_open::open_folder_in_background(std::path::Path::new(
                        &self.settings.recordings_folder,
                    ));
                }
                if !confirming
                    && ui
                        .add(
                            ActionButton::new(ButtonKind::Ghost, "Escribir ruta")
                                .icon(icons::PENCIL_SIMPLE)
                                .enabled(!recording)
                                .tooltip(if recording {
                                    "No disponible mientras grabas"
                                } else {
                                    "Escribe la ruta de la carpeta a mano"
                                }),
                        )
                        .clicked()
                {
                    self.sx.folder_confirm = Some(s.recordings_folder.clone());
                    self.sx.folder_error = None;
                }
            });
            self.picker_status(ui, PickTarget::RecordingsFolder);
            let Some(mut text) = self.sx.folder_confirm.take() else {
                return;
            };
            ui.add_space(SPACE_12);
            components::field_label(ui, "Carpeta nueva");
            components::text_input(ui, &mut text, f32::INFINITY);
            ui.add_space(SPACE_8);
            if ui
                .add(
                    ActionButton::new(ButtonKind::Secondary, "Elegir carpeta…")
                        .icon(icons::FOLDER_SIMPLE_PLUS)
                        .enabled(!recording && !picking)
                        .tooltip(change_tooltip(recording)),
                )
                .clicked()
            {
                self.open_folder_picker(ui.ctx(), PickTarget::RecordingsFolder, &text);
            }
            ui.add_space(SPACE_8);
            components::callout(
                ui,
                NoticeKind::Info,
                "Las grabaciones que ya tienes se quedan donde están y se siguen viendo en la \
                 biblioteca. Solo las nuevas se guardarán en la carpeta nueva. Scrivano no \
                 mueve ni borra nada.",
            );
            if crate::snap_paths::is_document_portal_path(std::path::Path::new(text.trim())) {
                ui.add_space(SPACE_8);
                components::callout(
                    ui,
                    NoticeKind::Info,
                    crate::folder_picker::DOCUMENT_PORTAL_NOTE,
                );
            }
            if let Some(error) = &self.sx.folder_error {
                ui.add_space(SPACE_8);
                components::callout(ui, NoticeKind::Error, error);
            }
            ui.add_space(SPACE_8);
            let mut keep = true;
            ui.horizontal(|ui| {
                if components::primary_button(ui, Some(icons::CHECK), "Usar esta carpeta").clicked()
                {
                    match settings_store::check_recordings_folder(&text) {
                        Ok(path) => {
                            s.recordings_folder = path.to_string_lossy().into_owned();
                            self.sx.folder_error = None;
                            self.sx.picker_unavailable = None;
                            keep = false;
                        }
                        Err(reason) => self.sx.folder_error = Some(reason),
                    }
                }
                if components::ghost_button(ui, None, "Cancelar").clicked() {
                    self.sx.folder_error = None;
                    self.sx.picker_unavailable = None;
                    keep = false;
                }
            });
            if keep {
                self.sx.folder_confirm = Some(text);
            }
        });
    }

    /// Opens the desktop's folder chooser for `target` (answer polled each frame).
    fn open_folder_picker(&mut self, ctx: &egui::Context, target: PickTarget, start: &str) {
        let title = match target {
            PickTarget::RecordingsFolder => "Carpeta de grabaciones",
            PickTarget::BackupFolder => "Carpeta para la copia de seguridad",
        };
        let request = PickRequest {
            title: title.to_string(),
            start: Some(PathBuf::from(start.trim())).filter(|p| p.is_absolute()),
            parent_x11: self.x11_window,
        };
        let repaint = ctx.clone();
        let rx = folder_picker::spawn(request, move || repaint.request_repaint());
        self.sx.picker = Some((target, rx));
        self.sx.picker_unavailable = None;
    }

    /// Applies the folder chooser's answer, if any. Returns `true` while it is open.
    pub(super) fn poll_folder_picker(&mut self) -> bool {
        let Some((target, rx)) = &self.sx.picker else {
            return false;
        };
        let target = *target;
        let outcome = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => PickOutcome::Unavailable,
        };
        self.sx.picker = None;
        match (outcome, target) {
            (PickOutcome::Chosen(path), PickTarget::RecordingsFolder) => {
                let text = path.to_string_lossy().into_owned();
                // Check at once (only an existing folder: nothing is created before the
                // confirmation) so a forbidden place is explained before confirming.
                self.sx.folder_error = if path.is_dir() {
                    settings_store::check_recordings_folder(&text).err()
                } else {
                    None
                };
                self.sx.folder_confirm = Some(text);
            }
            (PickOutcome::Chosen(path), PickTarget::BackupFolder) => {
                self.sx.backup_dir = path.to_string_lossy().into_owned();
                self.sx.backup_result = None;
            }
            (PickOutcome::Cancelled, _) => {}
            (PickOutcome::Unavailable, target) => {
                self.sx.picker_unavailable = Some(target);
                if target == PickTarget::RecordingsFolder && self.sx.folder_confirm.is_none() {
                    // Fall back to the text field.
                    self.sx.folder_confirm = Some(self.settings.recordings_folder.clone());
                    self.sx.folder_error = None;
                }
            }
        }
        false
    }

    /// "Waiting for the chooser" line or the "chooser unavailable" notice for `target`.
    fn picker_status(&self, ui: &mut egui::Ui, target: PickTarget) {
        if matches!(&self.sx.picker, Some((t, _)) if *t == target) {
            ui.add_space(SPACE_8);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(meta(ui, "Elige la carpeta en la ventana del escritorio…"));
            });
        } else if self.sx.picker_unavailable == Some(target) {
            ui.add_space(SPACE_8);
            components::callout(
                ui,
                NoticeKind::Warning,
                folder_picker::PICKER_UNAVAILABLE_MESSAGE,
            );
        }
    }

    /// "Vaciar la papelera automáticamente" (off by default; turning it on asks first).
    fn retention_card(&mut self, ui: &mut egui::Ui, s: &mut AppSettings) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::TRASH,
                "Vaciar la papelera automáticamente",
                "Las grabaciones que borras van a la papelera, donde puedes recuperarlas. \
                 Con esta opción, las que lleven allí más de los días elegidos se borran \
                 para siempre.",
            );
            let width = components::field_width(ui);
            let mut chosen = None;
            components::combo_box(
                ui,
                "trash_retention",
                body(trash_retention::retention_label(s.trash_retention_days)),
                width,
                |ui| {
                    for (days, label) in RETENTION_CHOICES {
                        let selected = s.trash_retention_days == days;
                        if components::combo_option(ui, selected, body(label)).clicked() {
                            chosen = Some(days);
                        }
                    }
                },
            );
            match chosen {
                Some(0) => {
                    s.trash_retention_days = 0;
                    self.sx.retention_confirm = None;
                }
                Some(days) if days != s.trash_retention_days => {
                    self.sx.retention_confirm = Some(days);
                }
                _ => {}
            }
            if let Some(days) = self.sx.retention_confirm {
                ui.add_space(SPACE_8);
                components::callout(
                    ui,
                    NoticeKind::Warning,
                    &format!(
                        "Las grabaciones que lleven más de {days} días en la papelera se \
                         borrarán para siempre, con su audio. No se podrán recuperar."
                    ),
                );
                ui.add_space(SPACE_8);
                ui.horizontal(|ui| {
                    if components::danger_button(ui, None, "Sí, vaciarla automáticamente").clicked()
                    {
                        s.trash_retention_days = days;
                        self.sx.retention_confirm = None;
                    }
                    if components::ghost_button(ui, None, "Cancelar").clicked() {
                        self.sx.retention_confirm = None;
                    }
                });
            } else if s.trash_retention_days == 0 {
                ui.label(meta(ui, "Nada se borra solo: tú vacías la papelera."));
            }
        });
    }

    /// "Copia de seguridad": a verified copy of the library database to a folder.
    fn backup_card(&mut self, ui: &mut egui::Ui) {
        let running = self.sx.backup.is_some();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::DATABASE,
                "Copia de seguridad",
                "Guarda una copia de la biblioteca (títulos, textos, notas y tareas) en la \
                 carpeta que elijas. El audio no se copia: está en la carpeta de grabaciones.",
            );
            components::field_label(ui, "Carpeta de destino");
            components::text_input(ui, &mut self.sx.backup_dir, f32::INFINITY);
            ui.add_space(SPACE_8);
            let picking = self.sx.picker.is_some();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, "Crear copia")
                            .icon(icons::DOWNLOAD_SIMPLE)
                            .enabled(!running)
                            .tooltip("Copia y comprueba la biblioteca"),
                    )
                    .clicked()
                {
                    self.start_backup();
                }
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Ghost, "Elegir carpeta…")
                            .icon(icons::FOLDER_SIMPLE_PLUS)
                            .enabled(!picking)
                            .tooltip("Elige la carpeta de destino en el escritorio"),
                    )
                    .clicked()
                {
                    let start = self.sx.backup_dir.clone();
                    self.open_folder_picker(ui.ctx(), PickTarget::BackupFolder, &start);
                }
                if running {
                    ui.spinner();
                }
            });
            self.picker_status(ui, PickTarget::BackupFolder);
            match &self.sx.backup_result {
                Some(Ok((path, count))) => {
                    ui.add_space(SPACE_8);
                    let p = palette(ui);
                    let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action);
                    let text = format!(
                        "Copia creada y comprobada ({count} grabaciones): {}",
                        path.display()
                    );
                    components::icon_text(ui, icons::CHECK_CIRCLE, &text, style);
                    if let Some(folder) = path.parent() {
                        if components::ghost_button(ui, Some(icons::FOLDER_OPEN), "Abrir carpeta")
                            .clicked()
                        {
                            crate::system_open::open_folder_in_background(folder);
                        }
                    }
                }
                Some(Err(reason)) => {
                    ui.add_space(SPACE_8);
                    components::callout(ui, NoticeKind::Error, reason);
                }
                None => {}
            }
        });
    }

    fn start_backup(&mut self) {
        let dir = PathBuf::from(self.sx.backup_dir.trim());
        if !dir.is_absolute() {
            self.sx.backup_result = Some(Err(
                "Escribe la ruta completa de la carpeta (empieza por «/»).".into(),
            ));
            return;
        }
        let name = format!(
            "scrivano-copia-{}.db",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        let dest = dir.join(name);
        let db_path = super::capture::db_path();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = std::fs::create_dir_all(&dir)
                .map_err(|_| "No se pudo crear la carpeta de destino.".to_string())
                .and_then(|()| {
                    crate::database::Database::open(&db_path)
                        .map_err(|_| "No se pudo abrir la biblioteca.".to_string())
                })
                .and_then(|db| {
                    db.backup_to(&dest).map_err(|e| {
                        eprintln!("[backup] {e:#}");
                        "No se pudo crear la copia. Comprueba que hay espacio y permisos en \
                         esa carpeta."
                            .to_string()
                    })
                })
                .map(|count| (dest, count));
            let _ = tx.send(result);
        });
        self.sx.backup = Some(rx);
        self.sx.backup_result = None;
    }
}

/// Tooltip of the "choose another folder" buttons.
fn change_tooltip(recording: bool) -> &'static str {
    if recording {
        "No disponible mientras grabas"
    } else {
        "Elige otra carpeta para las grabaciones nuevas"
    }
}

/// Theme, interface scale and reduced motion (previewed while the screen is open).
fn appearance_card(ui: &mut egui::Ui, s: &mut AppSettings) {
    components::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        components::card_title(ui, icons::PALETTE, "Apariencia");
        components::field_label(ui, "Tema");
        let options: Vec<(ThemeMode, &str)> =
            ThemeMode::ALL.iter().map(|m| (*m, m.label())).collect();
        components::segmented(ui, &mut s.theme_mode, &options);
        ui.add_space(SPACE_4);
        ui.label(meta(
            ui,
            "Lo ves al momento; se conserva al guardar. «Sistema» sigue el modo claro u \
             oscuro del escritorio.",
        ));
        ui.add_space(SPACE_12);
        components::field_label(ui, "Tamaño de la interfaz");
        let current = settings_store::UI_SCALES
            .iter()
            .find(|(v, _)| (*v - s.ui_scale).abs() < 0.01)
            .map_or_else(
                || format!("{:.0} %", s.ui_scale * 100.0),
                |(_, l)| l.to_string(),
            );
        let width = components::field_width(ui);
        let mut chosen = None;
        components::combo_box(ui, "ui_scale", body(current), width, |ui| {
            for (value, label) in settings_store::UI_SCALES {
                let selected = (value - s.ui_scale).abs() < 0.01;
                if components::combo_option(ui, selected, body(label)).clicked() {
                    chosen = Some(value);
                }
            }
        });
        if let Some(value) = chosen {
            s.ui_scale = value;
        }
        ui.add_space(SPACE_12);
        components::checkbox(ui, &mut s.reduce_motion, body("Reducir movimiento")).on_hover_text(
            "Mientras grabas, muestra los niveles solo en números, sin barras que se mueven.",
        );
    });
}

/// Next key combination pressed while "Cambiar" waits: `Some(None)` = Escape (cancel),
/// `Some(Some(chord))` = a new chord, `None` = nothing yet. The keys are consumed so
/// they do not trigger anything else.
fn captured_chord(ctx: &egui::Context) -> Option<Option<Chord>> {
    let pressed = ctx.input(|i| {
        i.events.iter().find_map(|event| match event {
            Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } => Some((*key, *modifiers)),
            _ => None,
        })
    })?;
    let (key, modifiers) = pressed;
    ctx.input_mut(|i| i.consume_key(modifiers, key));
    if key == Key::Escape && modifiers.is_none() {
        return Some(None);
    }
    Some(Some(Chord::from_event(key, modifiers)))
}
