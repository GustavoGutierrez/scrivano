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
use crate::i18n::UiLanguage;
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
        self.browser_integration_card(ui, &mut draft.settings);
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
            components::card_title(ui, icons::MAGIC_WAND,
                tr!(es: "Asistente de configuración", en: "Setup assistant"),
            );
            ui.label(meta(
                ui,
                tr!(
                    es: "Revisa los permisos, prueba el micrófono y elige el idioma paso a paso.",
                    en: "Check permissions, test the microphone and pick the language, step by step."
                ),
            ));
            ui.add_space(SPACE_8);
            ui.horizontal_wrapped(|ui| {
                if components::secondary_button(ui, Some(icons::MAGIC_WAND),
                    tr!(es: "Abrir el asistente", en: "Open the assistant"),
                )
                    .clicked()
                {
                    self.open_onboarding();
                }
                if components::ghost_button(ui, Some(icons::LIFEBUOY),
                    tr!(es: "Estado y ayuda", en: "Status & help"),
                ).clicked() {
                    self.open_health(ui.ctx());
                }
            });
        });
        ui.add_space(SPACE_16);
        let accepted = crate::terms::accepted_label(
            self.settings.terms_version.as_deref(),
            self.settings.terms_accepted_at.as_deref(),
        );
        super::about::render_about_card(ui, accepted.as_deref());
    }

    /// "Bandeja del sistema": when the tray icon shows and what closing the window does
    /// while recording.
    fn tray_settings_card(&mut self, ui: &mut egui::Ui, s: &mut AppSettings) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::TRAY,
                tr!(es: "Bandeja del sistema", en: "System tray"),
                tr!(
                    es: "Un icono junto al reloj del escritorio para pausar, añadir marcadores o \
                 finalizar sin abrir la ventana. En GNOME necesita la extensión de \
                 indicadores de aplicaciones (viene activada en Ubuntu).",
                    en: "An icon next to the desktop clock to pause, add bookmarks or finish \
                 without opening the window. On GNOME it needs the app indicators extension \
                 (on by default in Ubuntu)."
                ),
            );
            if !cfg!(feature = "tray-icon") {
                ui.label(meta(
                    ui,
                    tr!(
                        es: "Esta versión de Scrivano no incluye el icono de la bandeja. Al cerrar la \
                     ventana mientras grabas, se minimiza.",
                        en: "This version of Scrivano has no tray icon. Closing the window while \
                     recording minimizes it."
                    ),
                ));
                return;
            }
            components::field_label(ui, tr!(es: "Mostrar el icono", en: "Show the icon"));
            let options: Vec<(TrayIconMode, &str)> =
                TrayIconMode::ALL.iter().map(|m| (*m, m.label())).collect();
            components::segmented(ui, &mut s.tray_icon_mode, &options);
            ui.add_space(SPACE_12);
            components::field_label_help(
                ui,
                tr!(
                    es: "Al cerrar la ventana mientras grabas",
                    en: "When you close the window while recording"
                ),
                tr!(
                    es: "Cerrar la ventana nunca detiene la grabación. Scrivano te pregunta si quieres \
                 seguir grabando en segundo plano o finalizar y salir. Solo se oculta si el \
                 icono de la bandeja se ve; si no, se minimiza para que puedas volver desde la \
                 barra de tareas.",
                    en: "Closing the window never stops the recording. Scrivano asks whether to keep \
                 recording in the background or finish and quit. The window only hides if the \
                 tray icon is visible; otherwise it minimizes so you can return from the \
                 taskbar."
                ),
            );
            let now = if self.hub.snapshot().tray_verified {
                tr!(
                    es: "Ahora mismo se ocultaría: el icono de la bandeja está visible.",
                    en: "Right now it would hide: the tray icon is visible."
                )
            } else {
                tr!(
                    es: "Ahora mismo se minimizaría: no se detecta el icono en la bandeja del sistema.",
                    en: "Right now it would minimize: no icon detected in the system tray."
                )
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
                tr!(es: "Atajos de teclado", en: "Keyboard shortcuts"),
                tr!(
                    es: "Funcionan con la ventana de Scrivano activa, nunca mientras escribes en un \
                 campo de texto. La barra espaciadora y las flechas controlan el reproductor.",
                    en: "They work while the Scrivano window is active, never while you type in a \
                 text field. The space bar and arrow keys control the player."
                ),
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
                                    .tooltip(tr!(
                                        es: "Volver al atajo original",
                                        en: "Back to the original shortcut"
                                    ))
                                    .accessible(tr!(es: "Restablecer", en: "Reset")),
                            )
                            .clicked()
                        {
                            s.shortcuts.remove(action.id());
                            self.sx.binding_error = None;
                        }
                        let waiting = self.sx.rebinding == Some(action);
                        let label = if waiting {
                            tr!(es: "Pulsa las teclas…", en: "Press the keys…")
                        } else {
                            tr!(es: "Cambiar", en: "Change")
                        };
                        if ui
                            .add(
                                ActionButton::new(ButtonKind::Secondary, label)
                                    .tooltip(tr!(
                                        es: "Pulsa la combinación nueva; Escape cancela",
                                        en: "Press the new combination; Escape cancels"
                                    )),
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
                    ActionButton::new(
                        ButtonKind::Ghost,
                        tr!(es: "Restablecer todos", en: "Reset all"),
                    )
                    .icon(icons::ARROW_COUNTER_CLOCKWISE)
                    .enabled(!s.shortcuts.is_empty())
                    .tooltip(tr!(
                        es: "Vuelve a los atajos originales",
                        en: "Go back to the original shortcuts"
                    )),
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
                tr!(es: "Carpeta de grabaciones", en: "Recordings folder"),
                tr!(
                    es: "Donde se guarda el audio de las grabaciones nuevas.",
                    en: "Where the audio of new recordings is saved."
                ),
            );
            ui.label(body(&s.recordings_folder));
            ui.add_space(SPACE_8);
            let confirming = self.sx.folder_confirm.is_some();
            ui.horizontal_wrapped(|ui| {
                if !confirming
                    && ui
                        .add(
                            ActionButton::new(ButtonKind::Primary, choose_folder_label())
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
                if components::secondary_button(
                    ui,
                    Some(icons::FOLDER_OPEN),
                    tr!(es: "Abrir carpeta", en: "Open folder"),
                )
                    .clicked()
                {
                    crate::system_open::open_folder_in_background(std::path::Path::new(
                        &self.settings.recordings_folder,
                    ));
                }
                if !confirming
                    && ui
                        .add(
                            ActionButton::new(
                                ButtonKind::Ghost,
                                tr!(es: "Escribir ruta", en: "Type path"),
                            )
                                .icon(icons::PENCIL_SIMPLE)
                                .enabled(!recording)
                                .tooltip(if recording {
                                    unavailable_while_recording()
                                } else {
                                    tr!(
                                        es: "Escribe la ruta de la carpeta a mano",
                                        en: "Type the folder path by hand"
                                    )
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
            components::field_label(ui, tr!(es: "Carpeta nueva", en: "New folder"));
            components::text_input(ui, &mut text, f32::INFINITY);
            ui.add_space(SPACE_8);
            if ui
                .add(
                    ActionButton::new(ButtonKind::Secondary, choose_folder_label())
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
                tr!(
                    es: "Las grabaciones que ya tienes se quedan donde están y se siguen viendo en la \
                 biblioteca. Solo las nuevas se guardarán en la carpeta nueva. Scrivano no \
                 mueve ni borra nada.",
                    en: "Your existing recordings stay where they are and still show in the \
                 library. Only new ones are saved to the new folder. Scrivano does not move or \
                 delete anything."
                ),
            );
            if crate::snap_paths::is_document_portal_path(std::path::Path::new(text.trim())) {
                ui.add_space(SPACE_8);
                components::callout(
                    ui,
                    NoticeKind::Info,
                    crate::folder_picker::document_portal_note(),
                );
            }
            if let Some(error) = &self.sx.folder_error {
                ui.add_space(SPACE_8);
                components::callout(ui, NoticeKind::Error, error);
            }
            ui.add_space(SPACE_8);
            let mut keep = true;
            ui.horizontal(|ui| {
                if components::primary_button(
                    ui,
                    Some(icons::CHECK),
                    tr!(es: "Usar esta carpeta", en: "Use this folder"),
                )
                .clicked()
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
                if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel")).clicked() {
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
            PickTarget::RecordingsFolder => {
                tr!(es: "Carpeta de grabaciones", en: "Recordings folder")
            }
            PickTarget::BackupFolder => {
                tr!(es: "Carpeta para la copia de seguridad", en: "Folder for the backup")
            }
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
                ui.label(meta(
                    ui,
                    tr!(
                        es: "Elige la carpeta en la ventana del escritorio…",
                        en: "Choose the folder in the desktop window…"
                    ),
                ));
            });
        } else if self.sx.picker_unavailable == Some(target) {
            ui.add_space(SPACE_8);
            components::callout(
                ui,
                NoticeKind::Warning,
                folder_picker::picker_unavailable_message(),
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
                tr!(
                    es: "Vaciar la papelera automáticamente",
                    en: "Empty the trash automatically"
                ),
                tr!(
                    es: "Las grabaciones que borras van a la papelera, donde puedes recuperarlas. \
                 Con esta opción, las que lleven allí más de los días elegidos se borran \
                 para siempre.",
                    en: "Recordings you delete go to the trash, where you can restore them. With \
                 this option, those that have been there longer than the chosen days are \
                 deleted permanently."
                ),
            );
            let width = components::field_width(ui);
            let mut chosen = None;
            components::combo_box(
                ui,
                "trash_retention",
                body(trash_retention::retention_label(s.trash_retention_days)),
                width,
                |ui| {
                    for (days, _) in RETENTION_CHOICES {
                        let selected = s.trash_retention_days == days;
                        let label = trash_retention::retention_label(days);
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
                    &trn!(
                        days,
                        es: [
                            "Las grabaciones que lleven más de {days} día en la papelera se \
                         borrarán para siempre, con su audio. No se podrán recuperar.",
                            "Las grabaciones que lleven más de {days} días en la papelera se \
                         borrarán para siempre, con su audio. No se podrán recuperar."
                        ],
                        en: [
                            "Recordings in the trash for more than {days} day will be deleted \
                         permanently, with their audio. They cannot be restored.",
                            "Recordings in the trash for more than {days} days will be deleted \
                         permanently, with their audio. They cannot be restored."
                        ]
                    ),
                );
                ui.add_space(SPACE_8);
                ui.horizontal(|ui| {
                    if components::danger_button(
                        ui,
                        None,
                        tr!(es: "Sí, vaciarla automáticamente", en: "Yes, empty it automatically"),
                    )
                    .clicked()
                    {
                        s.trash_retention_days = days;
                        self.sx.retention_confirm = None;
                    }
                    if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel"))
                        .clicked()
                    {
                        self.sx.retention_confirm = None;
                    }
                });
            } else if s.trash_retention_days == 0 {
                ui.label(meta(
                    ui,
                    tr!(
                        es: "Nada se borra solo: tú vacías la papelera.",
                        en: "Nothing is deleted on its own: you empty the trash."
                    ),
                ));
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
                tr!(es: "Copia de seguridad", en: "Backup"),
                tr!(
                    es: "Guarda una copia de la biblioteca (títulos, textos, notas y tareas) en la \
                 carpeta que elijas. El audio no se copia: está en la carpeta de grabaciones.",
                    en: "Saves a copy of the library (titles, texts, notes and tasks) to the folder \
                 you choose. Audio is not copied: it stays in the recordings folder."
                ),
            );
            components::field_label(ui, tr!(es: "Carpeta de destino", en: "Destination folder"));
            components::text_input(ui, &mut self.sx.backup_dir, f32::INFINITY);
            ui.add_space(SPACE_8);
            let picking = self.sx.picker.is_some();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Secondary,
                            tr!(es: "Crear copia", en: "Create backup"),
                        )
                        .icon(icons::DOWNLOAD_SIMPLE)
                        .enabled(!running)
                        .tooltip(tr!(
                            es: "Copia y comprueba la biblioteca",
                            en: "Copies and checks the library"
                        )),
                    )
                    .clicked()
                {
                    self.start_backup();
                }
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Ghost, choose_folder_label())
                            .icon(icons::FOLDER_SIMPLE_PLUS)
                            .enabled(!picking)
                            .tooltip(tr!(
                                es: "Elige la carpeta de destino en el escritorio",
                                en: "Choose the destination folder on the desktop"
                            )),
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
                    let shown = path.display();
                    let text = trn!(
                        count,
                        es: [
                            "Copia creada y comprobada ({count} grabación): {shown}",
                            "Copia creada y comprobada ({count} grabaciones): {shown}"
                        ],
                        en: [
                            "Backup created and checked ({count} recording): {shown}",
                            "Backup created and checked ({count} recordings): {shown}"
                        ]
                    );
                    components::icon_text(ui, icons::CHECK_CIRCLE, &text, style);
                    if let Some(folder) = path.parent() {
                        if components::ghost_button(
                            ui,
                            Some(icons::FOLDER_OPEN),
                            tr!(es: "Abrir carpeta", en: "Open folder"),
                        )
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
            self.sx.backup_result = Some(Err(tr!(
                es: "Escribe la ruta completa de la carpeta (empieza por «/»).",
                en: "Type the full folder path (it starts with \"/\")."
            )
            .into()));
            return;
        }
        let name = format!(
            "scrivano-copia-{}.db", // i18n-ignore: file name
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        let dest = dir.join(name);
        let db_path = super::capture::db_path();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = std::fs::create_dir_all(&dir)
                .map_err(|_| {
                    tr!(
                        es: "No se pudo crear la carpeta de destino.",
                        en: "Could not create the destination folder."
                    )
                    .to_string()
                })
                .and_then(|()| {
                    crate::database::Database::open(&db_path)
                        .map_err(|_| {
                            tr!(
                                es: "No se pudo abrir la biblioteca.",
                                en: "Could not open the library."
                            )
                            .to_string()
                        })
                })
                .and_then(|db| {
                    db.backup_to(&dest).map_err(|e| {
                        eprintln!("[backup] {e:#}");
                        tr!(
                            es: "No se pudo crear la copia. Comprueba que hay espacio y permisos en \
                         esa carpeta.",
                            en: "Could not create the backup. Check that the folder has free space \
                         and write permission."
                        )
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
        unavailable_while_recording()
    } else {
        tr!(
            es: "Elige otra carpeta para las grabaciones nuevas",
            en: "Choose another folder for new recordings"
        )
    }
}

/// Tooltip of folder actions disabled during a recording.
fn unavailable_while_recording() -> &'static str {
    tr!(es: "No disponible mientras grabas", en: "Not available while recording")
}

/// Label of the buttons that open the desktop's folder chooser.
fn choose_folder_label() -> &'static str {
    tr!(es: "Elegir carpeta…", en: "Choose folder…")
}

/// Theme, interface scale and reduced motion (previewed while the screen is open).
fn appearance_card(ui: &mut egui::Ui, s: &mut AppSettings) {
    components::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        components::card_title(ui, icons::PALETTE, tr!(es: "Apariencia", en: "Appearance"));
        components::field_label(
            ui,
            tr!(es: "Idioma de la interfaz", en: "Interface language"),
        );
        let languages: Vec<(UiLanguage, &str)> =
            UiLanguage::ALL.iter().map(|l| (*l, l.label())).collect();
        components::segmented(ui, &mut s.ui_language, &languages);
        ui.add_space(SPACE_4);
        ui.label(meta(
            ui,
            tr!(
                es: "Cambia al momento; se conserva al guardar. «Sistema» usa el idioma del \
                     escritorio. Las notas de IA se escriben en el idioma de cada grabación.",
                en: "Changes right away and is kept when you save. \"System\" uses your \
                     desktop's language. AI notes are written in each recording's language."
            ),
        ));
        ui.add_space(SPACE_12);
        components::field_label(ui, tr!(es: "Tema", en: "Theme"));
        let options: Vec<(ThemeMode, &str)> =
            ThemeMode::ALL.iter().map(|m| (*m, m.label())).collect();
        components::segmented(ui, &mut s.theme_mode, &options);
        ui.add_space(SPACE_4);
        ui.label(meta(
            ui,
            tr!(
                es: "Lo ves al momento; se conserva al guardar. «Sistema» sigue el modo claro u \
             oscuro del escritorio.",
                en: "You see it right away; it is kept when you save. \"System\" follows the \
             desktop's light or dark mode."
            ),
        ));
        ui.add_space(SPACE_12);
        components::field_label(ui, tr!(es: "Tamaño de la interfaz", en: "Interface size"));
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
        components::checkbox(
            ui,
            &mut s.reduce_motion,
            body(tr!(es: "Reducir movimiento", en: "Reduce motion")),
        )
        .on_hover_text(tr!(
            es: "Mientras grabas, muestra los niveles solo en números, sin barras que se mueven.",
            en: "While recording, shows levels as numbers only, with no moving bars."
        ));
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
