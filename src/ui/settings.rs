//! Settings sections (central panel). Navigation lives in the left panel (`library.rs`).

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icons;

use crate::appearance::ThemeMode;
use crate::ollama;
use crate::tray_model::TrayIconMode;

use super::components::{self, IconTextStyle, NoticeKind};
use super::theme::*;
use super::{truncate_ui_text, App, SettingsSection};

impl App {
    pub(super) fn show_settings_central(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_source("settings_content_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(CONTENT_MAX_WIDTH.min(ui.available_width()));
                let (heading, subtitle) = section_copy(self.settings_section);
                components::screen_header(ui, heading, Some(subtitle));

                match self.settings_section {
                    SettingsSection::Audio => self.render_audio_section(ui),
                    SettingsSection::Transcription => self.render_transcription_section(ui),
                    SettingsSection::Ollama => self.render_ollama_section(ui),
                    SettingsSection::Summaries => self.render_summary_section(ui),
                    SettingsSection::Prompts => self.render_prompts_section(ui),
                    SettingsSection::System => self.render_system_section(ui),
                }

                ui.add_space(SPACE_24);
                ui.separator();
                ui.add_space(SPACE_12);
                self.save_footer(ui);
                ui.add_space(SPACE_24);
            });
    }

    fn save_footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some((msg, is_error)) = &self.config_save_notification {
                let p = palette(ui);
                let (glyph, color) = if *is_error {
                    (icons::WARNING_CIRCLE, p.destructive)
                } else {
                    (icons::CHECK_CIRCLE, p.action)
                };
                components::icon_text(ui, glyph, msg, IconTextStyle::body(color));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if components::primary_button(ui, Some(icons::CHECK), "Guardar cambios").clicked() {
                    self.save_settings();
                }
            });
        });
    }

    pub(super) fn save_settings(&mut self) {
        self.settings.input_device_id = self
            .input_devices
            .get(self.selected_input_index)
            .map(|(_, id)| id.clone());
        self.settings.output_device_id = self
            .output_devices
            .get(self.selected_output_index)
            .map(|(_, id)| id.clone());
        if let Some((_, path)) = self.available_models.get(self.selected_model_index) {
            self.settings.whisper_model = path.clone();
        }
        self.settings.ollama_enabled = self.ollama_enabled;
        self.settings.ollama_model = self
            .ollama_models
            .get(self.ollama_selected_index)
            .cloned()
            .unwrap_or_default();
        self.model_changed = false;
        if let Ok(port) = self.ollama_port_text.trim().parse::<u16>() {
            self.settings.ollama_port = port;
        }
        let (host, port) = crate::ollama::normalize_endpoint(
            &self.settings.ollama_host,
            self.settings.ollama_port,
        );
        self.settings.ollama_host = host;
        self.settings.ollama_port = port;
        self.ollama_port_text = port.to_string();
        crate::ollama::set_endpoint(&self.settings.ollama_host, self.settings.ollama_port);
        crate::ollama::set_remote_allowed(self.settings.ollama_remote_allowed);

        self.config_save_notification = Some(match self.settings.save() {
            Ok(()) => ("Cambios guardados".to_string(), false),
            Err(e) => (format!("No se pudieron guardar los cambios: {}", e), true),
        });
    }

    fn render_audio_section(&mut self, ui: &mut egui::Ui) {
        let recording = self.is_recording();
        if !recording {
            self.ensure_preview();
            // Live meters: keep drawing (~30 Hz) while the section is open.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                components::card_title(ui, icons::MICROPHONE, "Qué se graba");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if ui
                        .add(
                            components::ActionButton::new(
                                components::ButtonKind::Secondary,
                                "Actualizar dispositivos",
                            )
                            .icon(icons::ARROW_CLOCKWISE)
                            .enabled(!recording)
                            .tooltip("Busca de nuevo micrófonos y salidas; mantiene lo elegido"),
                        )
                        .clicked()
                    {
                        self.refresh_audio_devices();
                        self.stop_previews();
                    }
                });
            });
            let p = palette(ui);
            if self.input_devices.is_empty() {
                components::status_badge(ui, "No se encontró ningún micrófono", p.warning);
            } else {
                components::status_badge(ui, "Dispositivos encontrados", p.action);
            }
            ui.add_space(SPACE_16);
            if recording {
                components::callout(
                    ui,
                    components::NoticeKind::Info,
                    "Hay una grabación en curso: los cambios se aplicarán a la siguiente.",
                );
                ui.add_space(SPACE_12);
            }
            ui.add_enabled_ui(!recording, |ui| {
                self.capture_mode_picker(ui);
                ui.add_space(SPACE_12);
                self.capture_device_pickers(ui, "settings");
            });
            ui.add_space(SPACE_16);
            if let Some(preview) = self.preview.as_ref() {
                if let Some(needs) = self.viz_needs() {
                    preview.watch(needs);
                }
                let style = self.row_style(false);
                for view in super::capture::TrackMeterView::all(preview) {
                    super::recording::track_row(ui, &view, style);
                    ui.add_space(SPACE_8);
                }
            }
        });
        ui.add_space(SPACE_16);
        self.audio_test_card(ui, recording);
        ui.add_space(SPACE_16);
        components::collapsible(
            ui,
            "audio_advanced",
            section("Opciones avanzadas"),
            false,
            |ui| {
                let mut follow = self.settings.follow_default_output;
                if components::checkbox(
                    ui,
                    &mut follow,
                    body("Grabar siempre la salida predeterminada del equipo"),
                )
                .on_hover_text(
                    "Útil si cambias a menudo entre altavoces y auriculares: se graba la salida \
                 que esté activa al empezar.",
                )
                .changed()
                {
                    self.settings.follow_default_output = follow;
                    self.persist_capture_choices();
                }
                ui.add_space(SPACE_8);
                for (track, label) in [
                    (crate::capture::TrackKind::Mic, "Micrófono"),
                    (crate::capture::TrackKind::System, "Sonido del equipo"),
                ] {
                    let detail = match track {
                        crate::capture::TrackKind::Mic => self.mic_source().map(|(id, _)| id),
                        crate::capture::TrackKind::System => self
                            .system_source()
                            .map(|s| s.monitor.unwrap_or_else(|| "(sin monitor)".to_string())),
                    };
                    if let Some(detail) = detail {
                        ui.label(meta(ui, format!("{label}: {detail}")));
                    }
                }
            },
        );
    }

    /// "Probar 10 segundos": both tracks to memory, listen to each and to the mix.
    fn audio_test_card(&mut self, ui: &mut egui::Ui, recording: bool) {
        use super::capture::{AudioTest, TrackMeterView, TEST_SECONDS};
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::PLAY_CIRCLE,
                "Prueba de grabación",
                "Graba 10 segundos para que oigas cómo queda cada pista. La prueba no se \
                 guarda: se borra al salir de esta sección.",
            );
            match &self.audio_test {
                None => {
                    if ui
                        .add(
                            components::ActionButton::new(
                                components::ButtonKind::Secondary,
                                "Probar 10 segundos",
                            )
                            .icon(icons::RECORD)
                            .enabled(!recording)
                            .tooltip(if recording {
                                "No disponible mientras grabas"
                            } else {
                                "Habla y pon algo de sonido en el equipo durante la prueba"
                            }),
                        )
                        .clicked()
                    {
                        self.start_audio_test();
                    }
                }
                Some(AudioTest::Recording { metered, started }) => {
                    let left = TEST_SECONDS.saturating_sub(started.elapsed().as_secs());
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(body(format!(
                            "Grabando la prueba… quedan {left} s. Habla y pon algo de sonido."
                        )));
                    });
                    ui.add_space(SPACE_8);
                    if let Some(needs) = self.viz_needs() {
                        metered.watch(needs);
                    }
                    let style = self.row_style(false);
                    for view in TrackMeterView::all(metered) {
                        super::recording::track_row(ui, &view, style);
                        ui.add_space(SPACE_8);
                    }
                }
                Some(AudioTest::Saving(_)) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(body("Preparando la prueba para escucharla…"));
                    });
                }
                Some(AudioTest::Ready { files, .. }) => {
                    let files = files.clone();
                    ui.label(body("Escucha cómo ha quedado:"));
                    ui.add_space(SPACE_8);
                    ui.horizontal_wrapped(|ui| {
                        for file in &files {
                            #[cfg(feature = "audio-playback")]
                            if components::secondary_button(ui, Some(icons::PLAY), &file.label)
                                .clicked()
                            {
                                self.play_test_file(&file.path);
                            }
                            #[cfg(not(feature = "audio-playback"))]
                            ui.label(meta(ui, file.label.clone()));
                        }
                        if components::ghost_button(ui, Some(icons::TRASH), "Descartar prueba")
                            .clicked()
                        {
                            self.discard_audio_test();
                        }
                    });
                }
                Some(AudioTest::Failed(reason)) => {
                    let reason = reason.clone();
                    components::callout(ui, components::NoticeKind::Error, &reason);
                    ui.add_space(SPACE_8);
                    if components::secondary_button(ui, Some(icons::ARROW_CLOCKWISE), "Reintentar")
                        .clicked()
                    {
                        self.start_audio_test();
                    }
                }
            }
        });
    }

    fn render_transcription_section(&mut self, ui: &mut egui::Ui) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::WAVEFORM,
                "Modelo de transcripción",
                "Archivo que convierte la voz en texto en tu equipo. Los modelos más grandes \
                 entienden mejor, pero tardan más. Se cambia al reiniciar Scrivano.",
            );
            if self.available_models.is_empty() {
                let p = palette(ui);
                components::status_badge(ui, "No se encontraron modelos", p.destructive);
                ui.label(meta(
                    ui,
                    "Copia un archivo ggml-….bin en la carpeta de modelos y reinicia Scrivano.",
                ));
                ui.add_space(SPACE_8);
                if components::secondary_button(
                    ui,
                    Some(icons::FOLDER_OPEN),
                    "Abrir carpeta de modelos",
                )
                .clicked()
                {
                    self.apply_fix(crate::health::FixAction::OpenModelsFolder, ui.ctx());
                }
                return;
            }
            let current = self
                .available_models
                .get(self.selected_model_index)
                .map(|(n, _)| truncate_ui_text(n, 48))
                .unwrap_or_else(|| "—".to_string());
            let width = components::field_width(ui);
            let mut chosen = None;
            components::combo_box(ui, "whisper_model_settings", body(current), width, |ui| {
                for (i, (name, _)) in self.available_models.iter().enumerate() {
                    let selected = i == self.selected_model_index;
                    if components::combo_option(ui, selected, body(truncate_ui_text(name, 70)))
                        .on_hover_text(name)
                        .clicked()
                    {
                        chosen = Some(i);
                    }
                }
            });
            if let Some(i) = chosen {
                if i != self.selected_model_index {
                    self.selected_model_index = i;
                    self.model_changed = true;
                }
            }
            if let Some((_, path)) = self.available_models.get(self.selected_model_index) {
                ui.label(meta(ui, path.clone()));
            }
            if self.model_changed {
                ui.add_space(SPACE_8);
                ui.horizontal(|ui| {
                    let style = IconTextStyle::body(ui.visuals().text_color())
                        .icon_color(palette(ui).warning);
                    let text = "El modelo nuevo se usará al reiniciar Scrivano.";
                    components::icon_text(ui, icons::WARNING, text, style);
                });
            }
        });
    }

    fn render_ollama_section(&mut self, ui: &mut egui::Ui) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::SPARKLE,
                "IA local",
                "Ollama es un programa gratuito que ejecuta IA en tu equipo. Es opcional: \
                 mejora el texto y crea resúmenes sin enviar nada a internet.",
            );
            let p = palette(ui);
            if !self.ollama_available {
                components::status_badge(ui, "Ollama no está disponible", p.warning);
                ui.add_space(SPACE_8);
                ui.label(body_secondary(
                    ui,
                    "Instala Ollama y ponlo en marcha para mejorar el texto y crear resúmenes.",
                ));
                ui.add_space(SPACE_8);
                ui.horizontal_wrapped(|ui| {
                    if components::secondary_button(
                        ui,
                        Some(icons::DOWNLOAD_SIMPLE),
                        "Descargar Ollama",
                    )
                    .clicked()
                    {
                        self.apply_fix(crate::health::FixAction::OpenOllamaDownload, ui.ctx());
                    }
                    self.recheck_button(ui);
                });
                ui.add_space(SPACE_8);
                self.ollama_connection_fields(ui);
                return;
            }
            components::status_badge(ui, "Ollama disponible", p.action);
            ui.add_space(SPACE_12);
            components::checkbox(
                ui,
                &mut self.ollama_enabled,
                body("Mejorar el texto automáticamente al terminar de grabar"),
            );
            if !self.ollama_enabled {
                return;
            }

            ui.add_space(SPACE_16);
            components::field_label(ui, "Modelo");
            if self.ollama_models.is_empty() {
                ui.label(body("No hay modelos instalados.").color(p.destructive));
            } else {
                let current = self
                    .ollama_models
                    .get(self.ollama_selected_index)
                    .map(|name| truncate_ui_text(name, 48))
                    .unwrap_or_else(|| "—".to_string());
                let width = components::field_width(ui);
                let mut chosen = None;
                components::combo_box(ui, "ollama_model_settings", body(current), width, |ui| {
                    for (i, name) in self.ollama_models.iter().enumerate() {
                        let selected = i == self.ollama_selected_index;
                        if components::combo_option(ui, selected, body(truncate_ui_text(name, 70)))
                            .on_hover_text(name)
                            .clicked()
                        {
                            chosen = Some(i);
                        }
                    }
                });
                if let Some(i) = chosen {
                    self.ollama_selected_index = i;
                }
            }
            ui.add_space(SPACE_8);
            if components::secondary_button(ui, Some(icons::ARROW_CLOCKWISE), "Actualizar modelos")
                .clicked()
            {
                self.ollama_models = ollama::list_models();
                self.ollama_selected_index = self
                    .ollama_selected_index
                    .min(self.ollama_models.len().saturating_sub(1));
            }
            ui.add_space(SPACE_8);
            self.ollama_connection_fields(ui);
        });
    }

    /// Host and port of Ollama, behind "Conexión (avanzado)". Applied on "Guardar cambios".
    fn ollama_connection_fields(&mut self, ui: &mut egui::Ui) {
        components::collapsible(
            ui,
            "ollama_connection",
            body("Conexión (avanzado)"),
            false,
            |ui| {
                ui.label(meta(
                    ui,
                    "Solo cámbialo si Ollama funciona en otro equipo o en otro puerto. \
                     Pulsa «Guardar cambios» para aplicarlo.",
                ));
                ui.add_space(SPACE_8);
                let width = components::field_width(ui);
                components::field_label(ui, "Dirección");
                components::text_input(ui, &mut self.settings.ollama_host, width);
                ui.add_space(SPACE_8);
                components::field_label(ui, "Puerto");
                components::text_input(ui, &mut self.ollama_port_text, width);
                if self.ollama_port_text.trim().parse::<u16>().is_err() {
                    let p = palette(ui);
                    components::icon_text(
                        ui,
                        icons::WARNING,
                        "Escribe un número entre 1 y 65535.",
                        IconTextStyle::meta(ui.visuals().text_color()).icon_color(p.warning),
                    );
                }
                ui.add_space(SPACE_12);
                self.remote_provider_field(ui);
            },
        );
    }

    /// "Proveedor remoto": off by default. Turning it on asks for confirmation; even
    /// then every request shows the provider, the model and the exact text first.
    fn remote_provider_field(&mut self, ui: &mut egui::Ui) {
        let local = crate::notebook::llm::is_loopback_host(
            self.settings
                .ollama_host
                .trim()
                .trim_start_matches("http://")
                .trim_start_matches("https://"),
        );
        let mut allowed = self.settings.ollama_remote_allowed;
        if components::checkbox(ui, &mut allowed, "Permitir un proveedor remoto").changed() {
            if allowed {
                self.nb.remote_confirm = true;
            } else {
                self.settings.ollama_remote_allowed = false;
                self.nb.remote_confirm = false;
                self.save_settings();
            }
        }
        if self.nb.remote_confirm {
            ui.add_space(SPACE_8);
            components::callout(
                ui,
                NoticeKind::Warning,
                "Con esto, el texto de tus reuniones puede salir de este equipo hacia la \
                 dirección de arriba. Antes de cada envío verás el proveedor, el modelo y el \
                 texto exacto, y podrás negarte. Nada se reenvía solo.",
            );
            ui.add_space(SPACE_8);
            ui.horizontal(|ui| {
                if components::danger_button(ui, None, "Sí, permitirlo").clicked() {
                    self.settings.ollama_remote_allowed = true;
                    self.nb.remote_confirm = false;
                    self.save_settings();
                }
                if components::ghost_button(ui, None, "Cancelar").clicked() {
                    self.nb.remote_confirm = false;
                }
            });
        } else if !local && !self.settings.ollama_remote_allowed {
            ui.label(meta(
                ui,
                "Esta dirección no es de este equipo: no se enviará nada hasta que permitas \
                 un proveedor remoto.",
            ));
        } else {
            ui.label(meta(
                ui,
                "Los modelos «cloud» de Ollama nunca se usan sin un proveedor remoto permitido.",
            ));
        }
    }

    fn render_summary_section(&mut self, ui: &mut egui::Ui) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::STACK,
                "Resúmenes",
                "Scrivano usa la IA local (Ollama) para crear resúmenes, tareas y decisiones \
                 de cada grabación.",
            );
            if !(self.ollama_available && self.ollama_enabled) {
                ui.label(body_secondary(
                    ui,
                    "Activa la IA local en «IA (Ollama)» para configurar los resúmenes.",
                ));
                return;
            }

            components::field_label_help(
                ui,
                "Modelo para resúmenes",
                "El modelo de Ollama que escribe los resúmenes. Los más grandes resumen mejor, \
                 pero tardan más.",
            );
            if !self.ollama_models.is_empty() {
                let current = self.settings.summary_model.clone();
                let width = components::field_width(ui);
                let mut chosen = None;
                components::combo_box(
                    ui,
                    "summary_model_settings",
                    body(truncate_ui_text(&current, 48)),
                    width,
                    |ui| {
                        for name in &self.ollama_models {
                            if components::combo_option(
                                ui,
                                *name == current,
                                body(truncate_ui_text(name, 70)),
                            )
                            .on_hover_text(name)
                            .clicked()
                            {
                                chosen = Some(name.clone());
                            }
                        }
                    },
                );
                if let Some(name) = chosen {
                    self.settings.summary_model = name;
                }
            }

            ui.add_space(SPACE_16);
            components::field_label_help(
                ui,
                "Modo de generación",
                "«auto» funciona en casi todos los casos. «stream» muestra el texto mientras se \
                 escribe; «non_stream» espera a tenerlo completo.",
            );
            let width = components::field_width(ui);
            let current_mode = self.settings.summary_stream_mode.clone();
            let mut chosen_mode = None;
            components::combo_box(
                ui,
                "stream_mode_settings",
                body(&current_mode),
                width,
                |ui| {
                    for mode in ["auto", "stream", "non_stream"] {
                        if components::combo_option(ui, current_mode == mode, body(mode)).clicked()
                        {
                            chosen_mode = Some(mode.to_string());
                        }
                    }
                },
            );
            if let Some(mode) = chosen_mode {
                self.settings.summary_stream_mode = mode;
            }

            ui.add_space(SPACE_16);
            components::field_label_help(
                ui,
                "Razonamiento del modelo",
                "Algunos modelos «piensan» antes de responder. Normalmente conviene ocultarlo.",
            );
            let policy_label = |policy: &str| match policy {
                "hide_thinking" => "Ocultar siempre".to_string(),
                "store_but_hide" => "Guardar pero ocultar".to_string(),
                "show_for_debug" => "Mostrar (diagnóstico)".to_string(),
                other => other.to_string(),
            };
            let current_policy = self.settings.summary_thinking_policy.clone();
            let mut chosen_policy = None;
            components::combo_box(
                ui,
                "thinking_policy_settings",
                body(policy_label(&current_policy)),
                width,
                |ui| {
                    for policy in ["hide_thinking", "store_but_hide", "show_for_debug"] {
                        if components::combo_option(
                            ui,
                            current_policy == policy,
                            body(policy_label(policy)),
                        )
                        .clicked()
                        {
                            chosen_policy = Some(policy.to_string());
                        }
                    }
                },
            );
            if let Some(policy) = chosen_policy {
                self.settings.summary_thinking_policy = policy;
            }
        });
    }

    fn render_prompts_section(&mut self, ui: &mut egui::Ui) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::TERMINAL_WINDOW, "Instrucciones por tipo de resumen");
            ui.label(meta(
                ui,
                "Se añaden a las instrucciones de Scrivano. Déjalas vacías para usar las de siempre.",
            ));
            ui.add_space(SPACE_12);
            let settings = &mut self.settings;
            for (id, label, hint, value) in [
                (
                    "prompt_executive",
                    "Ejecutivo",
                    "Ej: Enfócate en puntos clave, contexto y decisiones finales.",
                    &mut settings.custom_prompt_executive,
                ),
                (
                    "prompt_tasks",
                    "Tareas",
                    "Ej: Lista tareas con responsable, fecha y prioridad.",
                    &mut settings.custom_prompt_tasks,
                ),
                (
                    "prompt_decisions",
                    "Decisiones",
                    "Ej: Extrae acuerdos, alcance y fecha de ejecución.",
                    &mut settings.custom_prompt_decisions,
                ),
            ] {
                components::collapsible(ui, id, body(label).strong(), false, |ui| {
                    ui.add_sized(
                        egui::vec2(ui.available_width(), PROMPT_EDITOR_HEIGHT),
                        egui::TextEdit::multiline(value)
                            .font(editor_font())
                            .hint_text(hint),
                    );
                });
                ui.add_space(SPACE_4);
            }
        });
    }

    fn render_system_section(&mut self, ui: &mut egui::Ui) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::PALETTE, "Apariencia");
            components::field_label(ui, "Tema");
            let options: Vec<(ThemeMode, &str)> =
                ThemeMode::ALL.iter().map(|m| (*m, m.label())).collect();
            if components::segmented(ui, &mut self.settings.theme_mode, &options)
                && self.settings.theme_mode == ThemeMode::System
            {
                self.refresh_desktop_theme();
            }
            ui.add_space(SPACE_4);
            ui.label(meta(
                ui,
                "Se aplica al instante. «Sistema» sigue el modo claro u oscuro del escritorio. \
                 Pulsa «Guardar cambios» para conservarlo.",
            ));
            ui.add_space(SPACE_12);
            components::checkbox(
                ui,
                &mut self.settings.reduce_motion,
                body("Reducir movimiento"),
            )
            .on_hover_text(
                "Mientras grabas, muestra los niveles solo en números, sin barras que se \
                 mueven.",
            );
        });

        ui.add_space(SPACE_16);
        self.tray_settings_card(ui);

        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::GLOBE,
                "Idioma de las grabaciones",
                "El idioma en el que se habla en tus grabaciones. Elegirlo bien mejora mucho el \
                 texto.",
            );
            let width = components::field_width(ui);
            let current = self.settings.language_default.clone();
            let label = |code: &str| match code {
                "es" => "Español".to_string(),
                "en" => "Inglés".to_string(),
                other => other.to_string(),
            };
            let mut chosen = None;
            components::combo_box(
                ui,
                "language_settings",
                body(label(&current)),
                width,
                |ui| {
                    for code in ["es", "en"] {
                        if components::combo_option(ui, current == code, body(label(code)))
                            .clicked()
                        {
                            chosen = Some(code.to_string());
                        }
                    }
                },
            );
            if let Some(code) = chosen {
                self.settings.language_default = code;
            }
        });

        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::KEYBOARD, "Atajos de teclado");
            ui.label(meta(ui, "Ctrl+K busca en la biblioteca."));
            ui.add_space(SPACE_8);
            let width = components::field_width(ui);
            components::field_label(ui, "Iniciar o detener");
            components::text_input(ui, &mut self.settings.hotkey_start_stop, width);
            ui.add_space(SPACE_8);
            components::field_label(ui, "Añadir marcador");
            components::text_input(ui, &mut self.settings.hotkey_highlight, width);
        });

        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(ui, icons::FOLDER, "Carpeta de grabaciones");
            components::text_input(ui, &mut self.settings.recordings_folder, f32::INFINITY);
        });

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
}

impl App {
    /// "Bandeja del sistema": when the tray icon shows and what closing the window does
    /// while recording.
    fn tray_settings_card(&mut self, ui: &mut egui::Ui) {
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
            if components::segmented(ui, &mut self.settings.tray_icon_mode, &options) {
                self.hub.set_tray_mode(self.settings.tray_icon_mode);
            }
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
}

/// Title and one-line description of each settings section.
fn section_copy(section: SettingsSection) -> (&'static str, &'static str) {
    match section {
        SettingsSection::Audio => ("Audio", "Elige de dónde se graba el sonido."),
        SettingsSection::Transcription => (
            "Transcripción",
            "El modelo que convierte la voz en texto, sin conexión a internet.",
        ),
        SettingsSection::Ollama => (
            "IA (Ollama)",
            "Mejora el texto y crea resúmenes con IA en tu equipo, sin enviar datos fuera.",
        ),
        SettingsSection::Summaries => ("Resúmenes", "Cómo se crean los resúmenes."),
        SettingsSection::Prompts => (
            "Prompts",
            "Instrucciones propias para cada tipo de resumen.",
        ),
        SettingsSection::System => (
            "Sistema",
            "Apariencia, bandeja, idioma, atajos, carpeta y datos de la aplicación.",
        ),
    }
}

/// Combo box listing `(name, id)` devices; updates `selected` on click.
pub(super) fn device_combo(
    ui: &mut egui::Ui,
    id_source: &str,
    devices: &[(String, String)],
    selected: &mut usize,
) {
    if devices.is_empty() {
        ui.label(body_secondary(ui, "No se encontraron dispositivos."));
        return;
    }
    let current = devices
        .get(*selected)
        .map(|(name, _)| truncate_ui_text(name, 48))
        .unwrap_or_else(|| "—".to_string());
    let width = components::field_width(ui);
    let mut chosen = None;
    components::combo_box(
        ui,
        id_source,
        RichText::new(current).size(FONT_BODY),
        width,
        |ui| {
            for (i, (name, _)) in devices.iter().enumerate() {
                if components::combo_option(ui, i == *selected, body(truncate_ui_text(name, 70)))
                    .on_hover_text(name)
                    .clicked()
                {
                    chosen = Some(i);
                }
            }
        },
    );
    if let Some(i) = chosen {
        *selected = i;
    }
}
