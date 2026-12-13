//! Ajustes → IA (provider: integrated model, Ollama or a local OpenAI-compatible server;
//! model, context, timeout, remote provider),
//! Resúmenes (what is created automatically) and Prompts (editor with history).
//! Every field edits the shared draft (see `settings.rs`).

use std::path::Path;
use std::sync::mpsc;

use eframe::egui::{self, Align, Layout};
use egui_phosphor::regular as icons;

use crate::audio_devices::AppSettings;
use crate::gpu_lease::GpuCoordinator;
use crate::models::catalog::{self, ModelKind};
use crate::notebook::embedded::{EmbeddedConfig, EmbeddedLlama, SpeedTest};
use crate::notebook::llm::{self, InstalledModel, ModelAdvice};
use crate::notebook::model::ArtifactKind;
use crate::notebook::openai_compat::{check_server, ServerConfig};
use crate::notebook::prompts::{self, PromptText};
use crate::settings_store::{self, AiProvider};

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::theme::*;
use super::{truncate_ui_text, App};

/// "Tamaño del contexto" choices (0 = what the model declares).
fn context_choices() -> [(u32, &'static str); 5] {
    [
        (
            0,
            tr!(
                es: "Automático (lo que indique el modelo)",
                en: "Automatic (what the model says)"
            ),
        ),
        (
            4_096,
            tr!(
                es: "4.096 tokens (equipos con poca memoria)",
                en: "4,096 tokens (computers with little memory)"
            ),
        ),
        (8_192, tr!(es: "8.192 tokens", en: "8,192 tokens")),
        (16_384, tr!(es: "16.384 tokens", en: "16,384 tokens")),
        (
            32_768,
            tr!(
                es: "32.768 tokens (reuniones largas, más memoria)",
                en: "32,768 tokens (long meetings, more memory)"
            ),
        ),
    ]
}

/// "Tiempo máximo por petición" choices, in seconds.
fn timeout_choices() -> [(u64, &'static str); 5] {
    [
        (120, tr!(es: "2 minutos", en: "2 minutes")),
        (300, tr!(es: "5 minutos", en: "5 minutes")),
        (600, tr!(es: "10 minutos", en: "10 minutes")),
        (900, tr!(es: "15 minutos", en: "15 minutes")),
        (1_800, tr!(es: "30 minutos", en: "30 minutes")),
    ]
}

/// Result of "Probar": verdict, device and speed in plain words.
fn speed_test_result(ui: &mut egui::Ui, test: &SpeedTest) {
    let p = palette(ui);
    let fast = test.tokens_per_second >= 10.0;
    let (glyph, color) = if fast {
        (icons::CHECK_CIRCLE, p.action)
    } else {
        (icons::INFO, p.warning)
    };
    let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(color);
    components::icon_text(ui, glyph, test.verdict(), style);
    if let Some(load) = &test.load {
        let device = load.device_label();
        ui.label(meta(
            ui,
            trf!(es: "Funciona en: {device}.", en: "Runs on: {device}."),
        ));
        if load.fell_back_to_cpu {
            ui.label(meta(
                ui,
                tr!(
                    es: "La tarjeta gráfica dio un error, así que se usa el procesador.",
                    en: "The graphics card gave an error, so the processor is used."
                ),
            ));
        }
    }
    // About three quarters of a word per token in Spanish.
    let words = (test.tokens_per_second * 0.75).round().max(1.0);
    let tokens = test.tokens_per_second;
    ui.label(meta(
        ui,
        trf!(
            es: "Escribe unas {words:.0} palabras por segundo ({tokens:.0} tokens/s).",
            en: "Writes about {words:.0} words per second ({tokens:.0} tokens/s)."
        ),
    ));
    let answer = &test.text;
    let answer = trf!(es: "Respuesta de prueba: «{answer}»", en: "Test answer: \"{answer}\"");
    ui.add(egui::Label::new(meta(ui, answer)).wrap(true));
}

/// Models to offer: those of the last "Probar conexión", else the known names.
fn known_models(checked: Option<&[InstalledModel]>, names: &[String]) -> Vec<InstalledModel> {
    match checked {
        Some(models) => models.to_vec(),
        None => names
            .iter()
            .map(|name| InstalledModel {
                name: name.clone(),
                billions: llm::billions_from_name(name),
                size: None,
            })
            .collect(),
    }
}

/// One choice of "Modelo para notas y resúmenes": a model of one provider.
#[derive(Debug, Clone, PartialEq)]
struct NotesChoice {
    provider: AiProvider,
    /// Catalog id (integrated AI) or model name (Ollama, OpenAI-compatible server).
    value: String,
    label: String,
}

/// The models that can write the notes, grouped by provider in the order of
/// [`AiProvider::ALL`]: the downloaded integrated models, the Ollama models and, by
/// name, the models of the other providers (`named`: local server, remote server,
/// OpenRouter, ChatGPT).
fn notes_model_groups(
    embedded: &[&'static catalog::CatalogModel],
    ollama: &[InstalledModel],
    named: &[(AiProvider, Vec<String>)],
) -> Vec<(AiProvider, Vec<NotesChoice>)> {
    AiProvider::ALL
        .iter()
        .map(|&provider| {
            let choices = match provider {
                AiProvider::Embedded => embedded
                    .iter()
                    .map(|m| NotesChoice {
                        provider,
                        value: m.id.to_string(),
                        label: m.display_name().to_string(),
                    })
                    .collect(),
                AiProvider::Ollama => ollama
                    .iter()
                    .map(|m| NotesChoice {
                        provider,
                        value: m.name.clone(),
                        label: m.name.clone(),
                    })
                    .collect(),
                _ => named
                    .iter()
                    .filter(|(p, _)| *p == provider)
                    .flat_map(|(_, names)| names)
                    .map(|name| NotesChoice {
                        provider,
                        value: name.clone(),
                        label: name.clone(),
                    })
                    .collect(),
            };
            (provider, choices)
        })
        .collect()
}

/// The provider in use and the model it writes the notes with.
fn notes_model_current(s: &AppSettings) -> (AiProvider, String) {
    let provider = s.ai_provider();
    let value = match provider {
        AiProvider::Embedded => s.embedded_model().id.to_string(),
        AiProvider::Ollama => s.summary_model.trim().to_string(),
        AiProvider::OpenAiCompatible => s.openai_model.trim().to_string(),
        AiProvider::RemoteOpenAi => s.remote_model.trim().to_string(),
        AiProvider::OpenRouter => s.openrouter_model.trim().to_string(),
        AiProvider::ChatGpt => s.chatgpt_model.trim().to_string(),
    };
    (provider, value)
}

/// Uses `choice` for the notes: its provider becomes the one in use.
fn apply_notes_choice(s: &mut AppSettings, choice: &NotesChoice) {
    s.ai_provider = Some(choice.provider);
    match choice.provider {
        AiProvider::Embedded => s.embedded_model = choice.value.clone(),
        AiProvider::Ollama => s.summary_model = choice.value.clone(),
        AiProvider::OpenAiCompatible => s.openai_model = choice.value.clone(),
        AiProvider::RemoteOpenAi => s.remote_model = choice.value.clone(),
        AiProvider::OpenRouter => s.openrouter_model = choice.value.clone(),
        AiProvider::ChatGpt => s.chatgpt_model = choice.value.clone(),
    }
}

/// Short name of a provider as a group title of the notes model list.
fn notes_group_title(provider: AiProvider) -> &'static str {
    match provider {
        AiProvider::Embedded => tr!(es: "IA integrada", en: "Integrated AI"),
        AiProvider::Ollama => "Ollama",
        AiProvider::OpenAiCompatible => {
            tr!(es: "Servidor compatible con OpenAI", en: "OpenAI-compatible server")
        }
        AiProvider::RemoteOpenAi => {
            tr!(es: "Servidor remoto (fuera de este equipo)", en: "Remote server (off this computer)")
        }
        AiProvider::OpenRouter => tr!(
            es: "OpenRouter (fuera de este equipo)",
            en: "OpenRouter (off this computer)"
        ),
        AiProvider::ChatGpt => tr!(
            es: "ChatGPT (fuera de este equipo)",
            en: "ChatGPT (off this computer)"
        ),
    }
}

/// What a provider's group says when it has no model to offer.
fn notes_group_empty(provider: AiProvider) -> &'static str {
    match provider {
        AiProvider::Embedded => tr!(
            es: "Ningún modelo descargado: descárgalo arriba, en «IA integrada».",
            en: "No model downloaded: download one above, in \"Integrated AI\"."
        ),
        AiProvider::Ollama => tr!(
            es: "Sin modelos conocidos: pulsa «Probar conexión» en Ollama.",
            en: "No known models: press \"Test connection\" in Ollama."
        ),
        AiProvider::OpenAiCompatible => tr!(
            es: "Sin modelos: comprueba el servidor en «Servidor compatible con OpenAI».",
            en: "No models: check the server in \"OpenAI-compatible server\"."
        ),
        AiProvider::RemoteOpenAi | AiProvider::OpenRouter | AiProvider::ChatGpt => tr!(
            es: "Sin modelos: elige este proveedor arriba y pulsa «Cargar modelos».",
            en: "No models: choose this provider above and press \"Load models\"."
        ),
    }
}

/// Combo with the installed models, a size/advice label per row and the advice of
/// the chosen one underneath.
fn model_picker(ui: &mut egui::Ui, id: &str, current: &mut String, models: &[InstalledModel]) {
    let width = components::field_width(ui);
    let shown = if current.is_empty() {
        tr!(es: "Elige un modelo", en: "Choose a model").to_string()
    } else {
        truncate_ui_text(current, 48)
    };
    let mut chosen = None;
    components::combo_box(ui, id, body(shown), width, |ui| {
        for model in models {
            let size = model
                .billions
                .filter(|b| *b >= 0.1)
                .map(|b| format!(" · {}B", format!("{b:.1}").trim_end_matches(".0")))
                .unwrap_or_default();
            let mark = match llm::model_advice(model) {
                ModelAdvice::Recommended => tr!(es: " · recomendado", en: " · recommended"),
                ModelAdvice::Cloud => tr!(es: " · en la nube", en: " · in the cloud"),
                _ => "",
            };
            let label = format!("{}{size}{mark}", truncate_ui_text(&model.name, 60));
            if components::combo_option(ui, model.name == *current, body(label))
                .on_hover_text(llm::model_advice(model).hint())
                .clicked()
            {
                chosen = Some(model.name.clone());
            }
        }
    });
    if let Some(name) = chosen {
        *current = name;
    }
    let selected = models.iter().find(|m| m.name == *current);
    if let Some(model) = selected {
        let advice = llm::model_advice(model);
        let p = palette(ui);
        let (glyph, color) = match advice {
            ModelAdvice::Recommended => (icons::CHECK_CIRCLE, p.action),
            ModelAdvice::Cloud => (icons::WARNING, p.destructive),
            _ => (icons::INFO, p.warning),
        };
        let style = IconTextStyle::meta(ui.visuals().text_color()).icon_color(color);
        components::icon_text(ui, glyph, advice.hint(), style);
    } else if !current.is_empty() {
        ui.label(meta(
            ui,
            tr!(
                es: "Este modelo no aparece entre los instalados. Pulsa «Probar conexión».",
                en: "This model is not among the installed ones. Press \"Test connection\"."
            ),
        ));
    }
}

impl App {
    // ── IA ──────────────────────────────────────────────────────────────────

    pub(super) fn render_ollama_section(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let provider = draft.settings.ai_provider();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::SPARKLE,
                tr!(es: "Proveedor de IA", en: "AI provider"),
                tr!(
                    es: "Quién escribe los títulos, resúmenes, tareas y decisiones. Las tres \
                 primeras opciones funcionan en este equipo; las otras envían el texto de la \
                 reunión a un servicio en internet y siempre preguntan antes de cada envío.",
                    en: "Who writes the titles, summaries, tasks and decisions. The first three \
                 options run on this computer; the others send the meeting text to an online \
                 service and always ask before each send."
                ),
            );
            ui.add_space(SPACE_8);
            for option in AiProvider::ALL {
                if components::radio_option(
                    ui,
                    provider == option,
                    option.label(),
                    option.description(),
                )
                .clicked()
                {
                    draft.settings.ai_provider = Some(option);
                }
                ui.add_space(SPACE_4);
            }
            ui.add_space(SPACE_8);
            super::settings_remote::destination_line(ui, &draft.settings);
        });
        let provider = draft.settings.ai_provider();
        self.sx.draft = Some(draft);
        ui.add_space(SPACE_16);
        match provider {
            AiProvider::Embedded => self.render_embedded_ai(ui),
            AiProvider::Ollama => self.render_ollama_cards(ui),
            AiProvider::OpenAiCompatible => self.render_openai_server(ui),
            AiProvider::RemoteOpenAi => self.render_remote_server(ui),
            AiProvider::OpenRouter => self.render_openrouter(ui),
            AiProvider::ChatGpt => self.render_chatgpt(ui),
        }
        ui.add_space(SPACE_16);
        self.render_send_without_asking(ui);
        self.render_ai_performance(ui);
    }

    /// "IA integrada": the text models (download, use) and "Probar".
    fn render_embedded_ai(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let chosen = draft.settings.embedded_model();
        let chosen_path = self.models.installed_path(chosen).map(Path::to_path_buf);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::CPU,
                tr!(es: "IA integrada", en: "Integrated AI"),
                tr!(
                    es: "Scrivano ejecuta el modelo en tu equipo, sin Ollama y sin internet. Se \
                 descarga una vez; usa la tarjeta gráfica si la hay y, si no, el procesador. \
                 Cuando no se usa, libera la memoria.",
                    en: "Scrivano runs the model on your computer, without Ollama or internet. It is \
                 downloaded once; it uses the graphics card if there is one, otherwise the \
                 processor. It frees the memory when not in use."
                ),
            );
            ui.add_space(SPACE_8);
            let shown = chosen_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned());
            if let Some(path) = self.model_catalog_list(ui, ModelKind::Text, shown.as_deref()) {
                let file = path.file_name().map(|f| f.to_string_lossy().into_owned());
                if let Some(model) = file.as_deref().and_then(catalog::by_file) {
                    draft.settings.embedded_model = model.id.to_string();
                }
            }
            if chosen_path.is_none() {
                ui.add_space(SPACE_8);
                components::callout(
                    ui,
                    NoticeKind::Info,
                    &trf!(
                        es: "Descarga «{}» (o elige otro modelo) para crear resúmenes, tareas y \
                         decisiones.",
                        en: "Download \"{}\" (or choose another model) to create summaries, tasks \
                         and decisions.",
                        chosen.name
                    ),
                );
            }
        });

        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::GAUGE,
                tr!(es: "Funcionamiento", en: "How it runs"),
                tr!(
                    es: "«Probar» carga el modelo y escribe una frase corta para medir la velocidad \
                 en tu equipo.",
                    en: "\"Test\" loads the model and writes a short sentence to measure the \
                 speed on your computer."
                ),
            );
            components::checkbox(
                ui,
                &mut draft.settings.embedded_cpu_only,
                body(tr!(
                    es: "Usar solo el procesador (sin tarjeta gráfica)",
                    en: "Use the processor only (no graphics card)"
                )),
            );
            ui.label(meta(
                ui,
                tr!(
                    es: "Actívalo solo si la tarjeta gráfica da problemas: es más lento.",
                    en: "Turn it on only if the graphics card causes problems: it is slower."
                ),
            ));
            ui.add_space(SPACE_12);
            let testing = self.sx.ai_test.is_some();
            ui.horizontal(|ui| {
                let tip = if chosen_path.is_some() {
                    tr!(
                        es: "Mide cuánto tarda la IA integrada en este equipo",
                        en: "Measures how fast the integrated AI is on this computer"
                    )
                } else {
                    tr!(
                        es: "Descarga antes el modelo elegido",
                        en: "Download the chosen model first"
                    )
                };
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, tr!(es: "Probar", en: "Test"))
                            .icon(icons::PLAY)
                            .enabled(!testing && chosen_path.is_some())
                            .tooltip(tip),
                    )
                    .clicked()
                {
                    if let Some(path) = chosen_path.clone() {
                        self.start_ai_test(EmbeddedConfig::from_settings(&draft.settings, path));
                    }
                }
                if testing {
                    ui.spinner();
                    ui.label(meta(
                        ui,
                        tr!(
                            es: "Cargando el modelo y escribiendo una frase de prueba…",
                            en: "Loading the model and writing a test sentence…"
                        ),
                    ));
                }
            });
            match &self.sx.ai_test_result {
                Some(Ok(test)) => {
                    ui.add_space(SPACE_8);
                    speed_test_result(ui, test);
                }
                Some(Err(reason)) => {
                    ui.add_space(SPACE_8);
                    components::callout(ui, NoticeKind::Error, reason);
                }
                None => {}
            }
        });
        self.sx.draft = Some(draft);
    }

    /// Runs "Probar" off the UI thread. The worker's copy of the model is freed first so
    /// the graphics card never holds two copies.
    fn start_ai_test(&mut self, config: EmbeddedConfig) {
        let current = self.worker.as_ref().and_then(|w| w.backend().ok());
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("ai-speed-test".into())
            .spawn(move || {
                if let Some(current) = current {
                    current.release();
                }
                let llama = EmbeddedLlama::coordinated(config, GpuCoordinator::shared());
                let result = llama.speed_test().map_err(|e| e.to_string());
                drop(llama);
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.sx.ai_test = Some(rx);
                self.sx.ai_test_result = None;
            }
            Err(_) => {
                self.sx.ai_test_result = Some(Err(tr!(
                    es: "No se pudo iniciar la prueba.",
                    en: "Could not start the test."
                )
                .to_string()));
            }
        }
    }

    /// "Servidor local compatible con OpenAI": address, key, model.
    fn render_openai_server(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let s = &mut draft.settings;
        if self.sx.server_port_text.is_empty() {
            self.sx.server_port_text = s.openai_port.to_string();
        }
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::PLUGS_CONNECTED,
                tr!(es: "Servidor local", en: "Local server"),
                tr!(
                    es: "Un servidor de IA que ya tengas en este equipo con la API de OpenAI \
                 (llama-server, LM Studio…). Por privacidad solo se aceptan direcciones de \
                 este equipo.",
                    en: "An AI server you already have on this computer with the OpenAI API \
                 (llama-server, LM Studio…). For privacy, only addresses of this computer \
                 are accepted."
                ),
            );
            let width = components::field_width(ui);
            components::field_label(ui, tr!(es: "Dirección", en: "Address"));
            components::text_input(ui, &mut s.openai_host, width);
            if !llm::is_loopback_host(s.openai_host.trim()) && !s.openai_host.trim().is_empty() {
                let p = palette(ui);
                let style = IconTextStyle::meta(ui.visuals().text_color()).icon_color(p.warning);
                components::icon_text(
                    ui,
                    icons::WARNING,
                    tr!(
                        es: "Esta dirección no es de este equipo: no se usará. Escribe 127.0.0.1 o \
                     localhost.",
                        en: "This address is not on this computer: it will not be used. Enter \
                     127.0.0.1 or localhost."
                    ),
                    style,
                );
            }
            ui.add_space(SPACE_8);
            components::field_label(ui, tr!(es: "Puerto", en: "Port"));
            components::text_input(ui, &mut self.sx.server_port_text, width);
            match self.sx.server_port_text.trim().parse::<u16>() {
                Ok(port) if port > 0 => s.openai_port = port,
                _ => {
                    s.openai_port = 0;
                    let p = palette(ui);
                    let style =
                        IconTextStyle::meta(ui.visuals().text_color()).icon_color(p.warning);
                    components::icon_text(
                        ui,
                        icons::WARNING,
                        tr!(
                            es: "Escribe un número entre 1 y 65535.",
                            en: "Enter a number from 1 to 65535."
                        ),
                        style,
                    );
                }
            }
            ui.add_space(SPACE_8);
            components::field_label_help(
                ui,
                tr!(es: "Clave (opcional)", en: "Key (optional)"),
                tr!(
                    es: "Solo si tu servidor la pide (por ejemplo, llama-server con --api-key).",
                    en: "Only if your server asks for one (for example, llama-server with --api-key)."
                ),
            );
            ui.label(meta(
                ui,
                tr!(
                    es: "Si hace falta, escríbela en «Clave del servidor local», debajo: se \
                 guarda en el llavero del sistema.",
                    en: "If needed, enter it in \"Local server key\" below: it is stored in the \
                 system keyring."
                ),
            ));
            ui.add_space(SPACE_12);
            let checking = self.sx.server_check.is_some();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Secondary,
                            tr!(es: "Probar conexión", en: "Test connection"),
                        )
                        .icon(icons::PLUGS)
                        .enabled(!checking && s.openai_port > 0)
                        .tooltip(tr!(
                            es: "Comprueba que el servidor responde y lista sus modelos",
                            en: "Checks that the server answers and lists its models"
                        )),
                    )
                    .clicked()
                {
                    let config = ServerConfig {
                        host: s.openai_host.clone(),
                        port: s.openai_port,
                        api_key: self
                            .credentials
                            .cached(&s.openai_key_ref)
                            .filter(|_| !s.openai_key_ref.is_empty())
                            .map(|k| k.expose().to_string())
                            .unwrap_or_default(),
                        allow_remote: false,
                    };
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let result = check_server(&config).map_err(|e| e.to_string());
                        let _ = tx.send(result);
                    });
                    self.sx.server_check = Some(rx);
                    self.sx.server_check_result = None;
                }
                if checking {
                    ui.spinner();
                }
            });
            let listed: Vec<String> = match &self.sx.server_check_result {
                Some(Ok(check)) => {
                    let p = palette(ui);
                    let count = check.models.len();
                    let text = trn!(
                        count,
                        es: [
                            "Conectado con el servidor: {count} modelo disponible.",
                            "Conectado con el servidor: {count} modelos disponibles."
                        ],
                        en: [
                            "Connected to the server: {count} model available.",
                            "Connected to the server: {count} models available."
                        ]
                    );
                    let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action);
                    components::icon_text(ui, icons::CHECK_CIRCLE, &text, style);
                    check.models.clone()
                }
                Some(Err(reason)) => {
                    components::callout(ui, NoticeKind::Error, reason);
                    Vec::new()
                }
                None => Vec::new(),
            };
            if s.openai_model.trim().is_empty() {
                if let Some(first) = listed.first() {
                    s.openai_model = first.clone();
                }
            }
            ui.add_space(SPACE_12);
            components::field_label(ui, tr!(es: "Modelo", en: "Model"));
            if listed.is_empty() {
                components::text_input(ui, &mut s.openai_model, width);
                ui.label(meta(
                    ui,
                    tr!(
                        es: "Pulsa «Probar conexión» para ver los modelos del servidor.",
                        en: "Press \"Test connection\" to see the server's models."
                    ),
                ));
            } else {
                let shown = if s.openai_model.is_empty() {
                    tr!(es: "Elige un modelo", en: "Choose a model").to_string()
                } else {
                    truncate_ui_text(&s.openai_model, 48)
                };
                let mut picked = None;
                components::combo_box(ui, "openai_model", body(shown), width, |ui| {
                    for name in &listed {
                        if components::combo_option(ui, *name == s.openai_model, body(name))
                            .clicked()
                        {
                            picked = Some(name.clone());
                        }
                    }
                });
                if let Some(name) = picked {
                    s.openai_model = name;
                }
            }
        });
        self.sx.draft = Some(draft);
        ui.add_space(SPACE_12);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(
                ui,
                icons::KEY,
                tr!(es: "Clave del servidor local", en: "Local server key"),
            );
            self.local_server_key_field(ui);
        });
    }

    fn render_ollama_cards(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let checked = match &self.sx.connection_result {
            Some(Ok(check)) => Some(check.models.as_slice()),
            _ => None,
        };
        let models = known_models(checked, &self.ollama_models);
        let s = &mut draft.settings;

        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::SPARKLE,
                tr!(es: "IA local", en: "Local AI"),
                tr!(
                    es: "Ollama es un programa gratuito que ejecuta IA en tu equipo. Es opcional: \
                 crea notas, tareas y decisiones sin enviar nada a internet.",
                    en: "Ollama is a free program that runs AI on your computer. It is optional: \
                 it creates notes, tasks and decisions without sending anything to the internet."
                ),
            );
            let p = palette(ui);
            if self.ollama_available {
                components::status_badge(
                    ui,
                    tr!(es: "Ollama disponible", en: "Ollama available"),
                    p.action,
                );
            } else {
                components::status_badge(
                    ui,
                    tr!(es: "Ollama no responde", en: "Ollama not responding"),
                    p.warning,
                );
                ui.add_space(SPACE_8);
                ui.horizontal_wrapped(|ui| {
                    if components::secondary_button(
                        ui,
                        Some(icons::DOWNLOAD_SIMPLE),
                        tr!(es: "Descargar Ollama", en: "Download Ollama"),
                    )
                    .clicked()
                    {
                        self.apply_fix(crate::health::FixAction::OpenOllamaDownload, ui.ctx());
                    }
                });
            }
            ui.add_space(SPACE_12);
            components::checkbox(
                ui,
                &mut s.ollama_enabled,
                body(tr!(es: "Usar la IA local", en: "Use local AI")),
            );
            ui.add_space(SPACE_16);
            components::field_label_help(
                ui,
                tr!(es: "Modelo", en: "Model"),
                tr!(
                    es: "Se recomiendan modelos de 7B o más y sin «razonamiento» (thinking): \
                 entienden mejor las tareas y decisiones y responden antes.",
                    en: "Models of 7B or more without \"thinking\" are recommended: \
                 they understand tasks and decisions better and answer sooner."
                ),
            );
            if models.is_empty() {
                ui.label(body_secondary(
                    ui,
                    tr!(
                        es: "No se conocen modelos instalados. Pulsa «Probar conexión».",
                        en: "No installed models known. Press \"Test connection\"."
                    ),
                ));
            } else {
                model_picker(ui, "ollama_model_settings", &mut s.ollama_model, &models);
            }
        });

        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::PLUGS_CONNECTED,
                tr!(es: "Conexión", en: "Connection"),
                tr!(
                    es: "Solo cámbialo si Ollama funciona en otro puerto o en otro equipo.",
                    en: "Only change it if Ollama runs on another port or another computer."
                ),
            );
            let width = components::field_width(ui);
            components::field_label(ui, tr!(es: "Dirección", en: "Address"));
            components::text_input(ui, &mut s.ollama_host, width);
            ui.add_space(SPACE_8);
            components::field_label(ui, tr!(es: "Puerto", en: "Port"));
            components::text_input(ui, &mut self.sx.port_text, width);
            match self.sx.port_text.trim().parse::<u16>() {
                Ok(port) if port > 0 => s.ollama_port = port,
                _ => {
                    s.ollama_port = 0;
                    let p = palette(ui);
                    let style =
                        IconTextStyle::meta(ui.visuals().text_color()).icon_color(p.warning);
                    components::icon_text(
                        ui,
                        icons::WARNING,
                        tr!(
                            es: "Escribe un número entre 1 y 65535.",
                            en: "Enter a number from 1 to 65535."
                        ),
                        style,
                    );
                }
            }
            ui.add_space(SPACE_12);
            let testing = self.sx.connection.is_some();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Secondary,
                            tr!(es: "Probar conexión", en: "Test connection"),
                        )
                        .icon(icons::PLUGS)
                        .enabled(!testing && s.ollama_port > 0)
                        .tooltip(tr!(
                            es: "Comprueba que Ollama responde y lista sus modelos",
                            en: "Checks that Ollama answers and lists its models"
                        )),
                    )
                    .clicked()
                {
                    let (tx, rx) = mpsc::channel();
                    let (host, port, remote) = (
                        s.ollama_host.clone(),
                        s.ollama_port,
                        s.ollama_remote_allowed,
                    );
                    std::thread::spawn(move || {
                        let result =
                            llm::test_connection(&host, port, remote).map_err(|e| e.to_string());
                        let _ = tx.send(result);
                    });
                    self.sx.connection = Some(rx);
                    self.sx.connection_result = None;
                }
                if testing {
                    ui.spinner();
                }
            });
            match &self.sx.connection_result {
                Some(Ok(check)) => {
                    let p = palette(ui);
                    let version = check
                        .version
                        .as_deref()
                        .map(|v| trf!(es: " (versión {v})", en: " (version {v})"))
                        .unwrap_or_default();
                    let count = check.models.len();
                    let text = trn!(
                        count,
                        es: [
                            "Conectado con Ollama{version}: {count} modelo instalado.",
                            "Conectado con Ollama{version}: {count} modelos instalados."
                        ],
                        en: [
                            "Connected to Ollama{version}: {count} model installed.",
                            "Connected to Ollama{version}: {count} models installed."
                        ]
                    );
                    let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(p.action);
                    components::icon_text(ui, icons::CHECK_CIRCLE, &text, style);
                }
                Some(Err(reason)) => components::callout(ui, NoticeKind::Error, reason),
                None => {}
            }
            ui.add_space(SPACE_12);
            remote_provider_field(ui, s, &mut self.sx.remote_confirm);
        });
        self.sx.draft = Some(draft);
    }

    /// "Rendimiento": context size and time limit (every provider).
    /// Destinations that get meeting text without the per-send dialog, each revocable.
    fn render_send_without_asking(&mut self, ui: &mut egui::Ui) {
        if self.settings.remote_send_without_asking.is_empty() {
            return;
        }
        let mut revoke = None;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::PAPER_PLANE_RIGHT,
                tr!(es: "Envíos sin preguntar", en: "Sent without asking"),
                tr!(
                    es: "Elegiste «Enviar siempre» para estos proveedores: el texto de las \
                         reuniones se les envía sin mostrar el aviso. Revócalo para que vuelva \
                         a preguntar.",
                    en: "You chose \"Always send\" for these providers: meeting text goes to \
                         them without the notice. Revoke it to be asked again."
                ),
            );
            ui.add_space(SPACE_8);
            for provider in &self.settings.remote_send_without_asking {
                ui.horizontal(|ui| {
                    ui.label(body(truncate_ui_text(provider, 60)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if components::secondary_button(ui, None, tr!(es: "Revocar", en: "Revoke"))
                            .clicked()
                        {
                            revoke = Some(provider.clone());
                        }
                    });
                });
            }
        });
        ui.add_space(SPACE_16);
        if let Some(provider) = revoke {
            self.persist_now(|s| s.remote_send_without_asking.retain(|p| *p != provider));
            self.consent_gate
                .set_always(self.settings.remote_send_without_asking.clone());
        }
    }

    fn render_ai_performance(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let s = &mut draft.settings;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::SLIDERS_HORIZONTAL,
                tr!(es: "Rendimiento", en: "Performance"),
                tr!(
                    es: "Si tu equipo tiene poca memoria o la IA tarda demasiado, baja el tamaño del \
                 contexto: las reuniones largas se procesan por partes.",
                    en: "If your computer has little memory or the AI takes too long, lower the \
                 context size: long meetings are processed in parts."
                ),
            );
            let width = components::field_width(ui);
            components::field_label(ui, tr!(es: "Tamaño del contexto", en: "Context size"));
            let context_choices = context_choices();
            let current = context_choices
                .iter()
                .find(|(v, _)| *v == s.ollama_context)
                .map_or_else(
                    || format!("{} tokens", s.ollama_context),
                    |(_, l)| l.to_string(),
                );
            let mut chosen = None;
            components::combo_box(ui, "ollama_context", body(current), width, |ui| {
                for (value, label) in context_choices {
                    if components::combo_option(ui, s.ollama_context == value, body(label))
                        .clicked()
                    {
                        chosen = Some(value);
                    }
                }
            });
            if let Some(value) = chosen {
                s.ollama_context = value;
            }
            ui.add_space(SPACE_12);
            components::field_label(
                ui,
                tr!(es: "Tiempo máximo por petición", en: "Time limit per request"),
            );
            let timeout_choices = timeout_choices();
            let current = timeout_choices
                .iter()
                .find(|(v, _)| *v == s.ollama_timeout_secs)
                .map_or_else(
                    || format!("{} s", s.ollama_timeout_secs),
                    |(_, l)| l.to_string(),
                );
            let mut chosen = None;
            components::combo_box(ui, "ollama_timeout", body(current), width, |ui| {
                for (value, label) in timeout_choices {
                    if components::combo_option(ui, s.ollama_timeout_secs == value, body(label))
                        .clicked()
                    {
                        chosen = Some(value);
                    }
                }
            });
            if let Some(value) = chosen {
                s.ollama_timeout_secs = value;
            }
            ui.label(meta(
                ui,
                tr!(
                    es: "Si una petición tarda más, se detiene y puedes reintentarla.",
                    en: "If a request takes longer, it stops and you can retry it."
                ),
            ));
        });

        self.sx.draft = Some(draft);
    }

    // ── Resúmenes ───────────────────────────────────────────────────────────

    pub(super) fn render_summary_section(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let checked = match &self.sx.connection_result {
            Some(Ok(check)) => Some(check.models.as_slice()),
            _ => None,
        };
        let models = known_models(checked, &self.ollama_models);
        let s = &mut draft.settings;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::STACK,
                tr!(es: "Al terminar cada grabación", en: "When each recording ends"),
                tr!(
                    es: "Cuando el texto está listo, la IA local crea estos resultados sola. Los demás \
                 puedes pedirlos cuando quieras desde cada grabación.",
                    en: "When the text is ready, the local AI creates these results by itself. You \
                 can ask for the others whenever you want from each recording."
                ),
            );
            if s.ai_provider() == AiProvider::Ollama && !s.ollama_enabled {
                components::callout(
                    ui,
                    NoticeKind::Info,
                    tr!(
                        es: "La IA local está desactivada: no se creará nada automáticamente. \
                     Actívala en «IA (Ollama)».",
                        en: "Local AI is turned off: nothing will be created automatically. \
                     Turn it on in \"AI (Ollama)\"."
                    ),
                );
                ui.add_space(SPACE_8);
            }
            for key in settings_store::AUTO_ARTIFACT_KEYS {
                let Some(kind) = ArtifactKind::from_key(key) else {
                    continue;
                };
                let mut on = s.auto_artifacts.iter().any(|k| k == key);
                if components::checkbox(ui, &mut on, body(kind.label()))
                    .on_hover_text(auto_hint(kind))
                    .changed()
                {
                    if on {
                        s.auto_artifacts.push(key.to_string());
                    } else {
                        s.auto_artifacts.retain(|k| k != key);
                    }
                }
            }
            ui.add_space(SPACE_4);
            ui.label(meta(
                ui,
                tr!(
                    es: "Cada resultado tarda un poco: con menos casillas, terminan antes.",
                    en: "Each result takes a while: with fewer boxes checked, they finish sooner."
                ),
            ));
        });
        ui.add_space(SPACE_16);
        let embedded: Vec<&'static catalog::CatalogModel> = catalog::of_kind(ModelKind::Text)
            .filter(|m| self.models.installed_path(m).is_some())
            .collect();
        let mut openai: Vec<String> = match &self.sx.server_check_result {
            Some(Ok(check)) => check.models.clone(),
            _ => Vec::new(),
        };
        let saved_openai = s.openai_model.trim().to_string();
        if !saved_openai.is_empty() && !openai.contains(&saved_openai) {
            openai.push(saved_openai);
        }
        let with_saved = |mut listed: Vec<String>, saved: &str| {
            let saved = saved.trim();
            if !saved.is_empty() && !listed.iter().any(|m| m == saved) {
                listed.push(saved.to_string());
            }
            listed
        };
        let named = [
            (AiProvider::OpenAiCompatible, openai),
            (
                AiProvider::RemoteOpenAi,
                with_saved(
                    self.listed_models(AiProvider::RemoteOpenAi),
                    &s.remote_model,
                ),
            ),
            (
                AiProvider::OpenRouter,
                with_saved(
                    self.listed_models(AiProvider::OpenRouter),
                    &s.openrouter_model,
                ),
            ),
            (
                AiProvider::ChatGpt,
                with_saved(self.listed_models(AiProvider::ChatGpt), &s.chatgpt_model),
            ),
        ];
        let groups = notes_model_groups(&embedded, &models, &named);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::SPARKLE,
                tr!(es: "Modelo para notas y resúmenes", en: "Model for notes and summaries"),
                tr!(
                    es: "Los modelos están agrupados por dónde se ejecutan. Al elegir uno de otro \
                 grupo, ese pasa a ser el que usa Scrivano para la IA.",
                    en: "Models are grouped by where they run. Choosing one from another group \
                 makes it the one Scrivano uses for the AI."
                ),
            );
            let (active, current) = notes_model_current(s);
            let current_label = groups
                .iter()
                .flat_map(|(_, choices)| choices)
                .find(|c| c.provider == active && c.value == current)
                .map(|c| c.label.clone());
            let shown = match current_label {
                Some(label) => format!(
                    "{} · {}",
                    truncate_ui_text(&label, 40),
                    notes_group_title(active)
                ),
                None => tr!(es: "Elige un modelo", en: "Choose a model").to_string(),
            };
            let width = components::field_width(ui);
            let mut chosen = None;
            components::combo_box(ui, "notes_model_settings", body(shown), width, |ui| {
                for (provider, choices) in &groups {
                    ui.add_space(SPACE_4);
                    let title = if *provider == active {
                        trf!(
                            es: "{title} · en uso",
                            en: "{title} · in use",
                            title = notes_group_title(*provider)
                        )
                    } else {
                        notes_group_title(*provider).to_string()
                    };
                    ui.label(section(title));
                    if choices.is_empty() {
                        ui.label(meta(ui, notes_group_empty(*provider)));
                    }
                    for choice in choices {
                        let selected = choice.provider == active && choice.value == current;
                        if components::combo_option(
                            ui,
                            selected,
                            body(truncate_ui_text(&choice.label, 60)),
                        )
                        .clicked()
                        {
                            chosen = Some(choice.clone());
                        }
                    }
                }
            });
            if let Some(choice) = chosen {
                apply_notes_choice(s, &choice);
            }
            let (active, _) = notes_model_current(s);
            ui.label(meta(
                ui,
                trf!(
                    es: "En uso: {provider}",
                    en: "In use: {provider}",
                    provider = notes_group_title(active)
                ),
            ));
        });
        self.sx.draft = Some(draft);
    }

    // ── Prompts ─────────────────────────────────────────────────────────────

    pub(super) fn render_prompts_section(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let kind = self.sx.prompt_kind;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::TERMINAL_WINDOW,
                tr!(es: "Instrucciones para la IA", en: "Instructions for the AI"),
                tr!(
                    es: "Cada tipo de resultado tiene unas instrucciones y un mensaje. Al guardar un \
                 cambio, los resultados hechos antes se marcan como desactualizados y puedes \
                 volver a crearlos.",
                    en: "Each kind of result has instructions and a message. When you save a \
                 change, results made before are marked as outdated and you can \
                 create them again."
                ),
            );
            let options: Vec<(ArtifactKind, &str)> =
                prompts::EDITABLE.iter().map(|k| (*k, k.label())).collect();
            let mut selected = kind;
            components::segmented(ui, &mut selected, &options);
            self.sx.prompt_kind = selected;
        });
        let kind = self.sx.prompt_kind;
        let text = draft
            .prompts
            .entry(kind)
            .or_insert_with(|| self.prompts.current(kind));
        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                components::card_title(ui, icons::PENCIL_SIMPLE, kind.label());
                let p = palette(ui);
                if *text == PromptText::original(kind) {
                    components::status_badge(ui, "Original", p.info);
                } else {
                    components::status_badge(
                        ui,
                        tr!(es: "Personalizado", en: "Customized"),
                        p.warning,
                    );
                }
                let version = self.prompts.version(kind);
                ui.label(meta(ui, trf!(es: "Versión {version}", en: "Version {version}")));
            });
            ui.add_space(SPACE_8);
            components::field_label_help(
                ui,
                tr!(es: "Instrucciones", en: "Instructions"),
                tr!(
                    es: "Qué debe hacer la IA y cómo responder. La transcripción nunca va aquí.",
                    en: "What the AI must do and how to answer. The transcript never goes here."
                ),
            );
            ui.add_sized(
                egui::vec2(ui.available_width(), PROMPT_EDITOR_HEIGHT * 2.0),
                egui::TextEdit::multiline(&mut text.system).font(editor_font()),
            );
            ui.add_space(SPACE_12);
            components::field_label_help(
                ui,
                tr!(es: "Mensaje", en: "Message"),
                &trf!(
                    es: "Lo que se envía junto a las instrucciones. Debe incluir {{fragmentos}} una vez: \
                 ahí va la transcripción.",
                    en: "What is sent with the instructions. It must include {{fragmentos}} once: \
                 that is where the transcript goes."
                ),
            );
            ui.add_sized(
                egui::vec2(ui.available_width(), PROMPT_EDITOR_HEIGHT),
                egui::TextEdit::multiline(&mut text.user).font(editor_font()),
            );
            ui.add_space(SPACE_8);
            let vars = prompts::variables()
                .iter()
                .map(|(v, d)| format!("{{{v}}} {d}"))
                .collect::<Vec<_>>()
                .join(" · ");
            ui.label(meta(ui, format!("Variables: {vars}")));
            let issues = prompts::validate(text);
            if !issues.is_empty() {
                ui.add_space(SPACE_8);
                let list = issues
                    .iter()
                    .map(|i| i.message())
                    .collect::<Vec<_>>()
                    .join("\n");
                components::callout(ui, NoticeKind::Error, &list);
            }
            ui.add_space(SPACE_12);
            let original = *text == PromptText::original(kind);
            if ui
                .add(
                    ActionButton::new(
                        ButtonKind::Secondary,
                        tr!(es: "Restaurar original", en: "Restore original"),
                    )
                    .icon(icons::ARROW_COUNTER_CLOCKWISE)
                    .enabled(!original)
                    .tooltip(tr!(
                        es: "Pone las instrucciones de Scrivano (se aplica al guardar)",
                        en: "Puts back Scrivano's instructions (applies when you save)"
                    )),
                )
                .clicked()
            {
                *text = PromptText::original(kind);
            }
        });
        ui.add_space(SPACE_16);
        let history = self.prompts.history(kind);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::CLOCK_COUNTER_CLOCKWISE,
                tr!(es: "Historial", en: "History"),
                tr!(
                    es: "Las versiones guardadas de este prompt (las últimas 20). «Usar esta versión» \
                 la copia en el editor; se aplica al guardar.",
                    en: "The saved versions of this prompt (the last 20). \"Use this version\" \
                 copies it into the editor; it applies when you save."
                ),
            );
            if history.is_empty() {
                ui.label(body_secondary(
                    ui,
                    tr!(
                        es: "Todavía no has cambiado este prompt: se usa el original (versión 1).",
                        en: "You have not changed this prompt yet: the original is used (version 1)."
                    ),
                ));
            }
            for version in history.iter().rev() {
                ui.add_space(SPACE_4);
                ui.horizontal(|ui| {
                    let current = version.version == self.prompts.version(kind);
                    let label = history_label(version.version, &version.saved_at, current);
                    let style = IconTextStyle::body(ui.visuals().text_color())
                        .icon_color(palette(ui).text_secondary);
                    components::icon_text(ui, icons::FILE_TEXT, &label, style)
                        .on_hover_text(truncate_ui_text(&version.text.system, 300));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let same = *text == version.text;
                        if ui
                            .add(
                                ActionButton::new(
                                    ButtonKind::Ghost,
                                    tr!(es: "Usar esta versión", en: "Use this version"),
                                )
                                .enabled(!same)
                                .tooltip(tr!(
                                    es: "Copia esta versión en el editor",
                                    en: "Copies this version into the editor"
                                )),
                            )
                            .clicked()
                        {
                            *text = version.text.clone();
                        }
                    });
                });
            }
        });
        self.sx.draft = Some(draft);
    }
}

/// One row of the prompt history: "Versión 3 · 2026-01-02 10:00 · en uso".
fn history_label(version: i64, saved_at: &str, in_use: bool) -> String {
    if in_use {
        trf!(
            es: "Versión {version} · {saved_at} · en uso",
            en: "Version {version} · {saved_at} · in use"
        )
    } else {
        trf!(es: "Versión {version} · {saved_at}", en: "Version {version} · {saved_at}")
    }
}

/// Tooltip of each automatic result.
fn auto_hint(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Executive => tr!(
            es: "Resumen corto con lo más importante",
            en: "Short summary with the key points"
        ),
        ArtifactKind::Complete => tr!(
            es: "Resumen por capítulos con alternativas y riesgos",
            en: "Summary by chapter with options and risks"
        ),
        ArtifactKind::Tasks => tr!(
            es: "Tareas con responsable y fecha",
            en: "Tasks with owner and due date"
        ),
        ArtifactKind::Decisions => tr!(
            es: "Decisiones tomadas y pendientes",
            en: "Decisions made and pending"
        ),
        _ => tr!(
            es: "Resultado creado con la IA local",
            en: "Result created with the local AI"
        ),
    }
}

/// "Permitir un proveedor remoto": off by default; turning it on asks first. Even then
/// every request shows the provider, the model and the exact text before sending.
fn remote_provider_field(ui: &mut egui::Ui, s: &mut AppSettings, confirm: &mut bool) {
    let local = llm::is_loopback_host(
        s.ollama_host
            .trim()
            .trim_start_matches("http://")
            .trim_start_matches("https://"),
    );
    let mut allowed = s.ollama_remote_allowed;
    if components::checkbox(
        ui,
        &mut allowed,
        body(tr!(
            es: "Permitir un proveedor remoto",
            en: "Allow a remote provider"
        )),
    )
    .changed()
    {
        if allowed {
            *confirm = true;
        } else {
            s.ollama_remote_allowed = false;
            *confirm = false;
        }
    }
    if *confirm {
        ui.add_space(SPACE_8);
        components::callout(
            ui,
            NoticeKind::Warning,
            tr!(
                es: "Con esto, el texto de tus reuniones puede salir de este equipo hacia la dirección \
             de arriba. Antes de cada envío verás el proveedor, el modelo y el texto exacto, y \
             podrás negarte. Nada se reenvía solo.",
                en: "With this, the text of your meetings can leave this computer for the address \
             above. Before each send you will see the provider, the model and the exact text, and \
             you can say no. Nothing is resent on its own."
            ),
        );
        ui.add_space(SPACE_8);
        ui.horizontal(|ui| {
            if components::danger_button(ui, None, tr!(es: "Sí, permitirlo", en: "Yes, allow it"))
                .clicked()
            {
                s.ollama_remote_allowed = true;
                *confirm = false;
            }
            if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel")).clicked() {
                *confirm = false;
            }
        });
    } else if !local && !s.ollama_remote_allowed {
        ui.label(meta(
            ui,
            tr!(
                es: "Esta dirección no es de este equipo: no se podrá guardar hasta que permitas un \
             proveedor remoto.",
                en: "This address is not on this computer: it cannot be saved until you allow a \
             remote provider."
            ),
        ));
    } else {
        ui.label(meta(
            ui,
            tr!(
                es: "Los modelos «cloud» de Ollama nunca se usan sin un proveedor remoto permitido.",
                en: "Ollama \"cloud\" models are never used without an allowed remote provider."
            ),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with_lang, Lang};

    fn ollama(name: &str) -> InstalledModel {
        InstalledModel {
            name: name.to_string(),
            billions: None,
            size: None,
        }
    }

    #[test]
    fn notes_models_are_grouped_by_provider_with_the_downloaded_integrated_ones() {
        let qwen = catalog::by_id("qwen3.5-4b-q4_k_m").expect("catalog");
        let groups = notes_model_groups(
            &[qwen],
            &[ollama("llama3.2"), ollama("qwen3:8b")],
            &[
                (AiProvider::OpenAiCompatible, vec!["gpt-local".to_string()]),
                (AiProvider::OpenRouter, vec!["openai/gpt-x".to_string()]),
            ],
        );
        let providers: Vec<AiProvider> = groups.iter().map(|(p, _)| *p).collect();
        assert_eq!(providers, AiProvider::ALL);
        assert_eq!(groups[0].1[0].value, qwen.id);
        assert_eq!(groups[0].1[0].label, qwen.display_name());
        assert_eq!(groups[1].1.len(), 2);
        assert_eq!(groups[2].1[0].value, "gpt-local");
        assert!(groups[3].1.is_empty());
        assert_eq!(groups[4].1[0].value, "openai/gpt-x");
        assert_eq!(groups[4].1[0].provider, AiProvider::OpenRouter);
        assert!(groups[5].1.is_empty());
    }

    #[test]
    fn the_current_notes_model_follows_the_active_provider() {
        let mut s = AppSettings {
            ai_provider: Some(AiProvider::Embedded),
            summary_model: "llama3.2".to_string(),
            ..AppSettings::default()
        };
        assert_eq!(
            notes_model_current(&s),
            (AiProvider::Embedded, s.embedded_model().id.to_string())
        );
        s.ai_provider = Some(AiProvider::Ollama);
        assert_eq!(
            notes_model_current(&s),
            (AiProvider::Ollama, "llama3.2".to_string())
        );
    }

    #[test]
    fn choosing_a_notes_model_of_another_group_switches_the_provider() {
        let mut s = AppSettings {
            ai_provider: Some(AiProvider::Ollama),
            ..AppSettings::default()
        };
        let choice = NotesChoice {
            provider: AiProvider::Embedded,
            value: "qwen3.5-2b-q4_k_m".to_string(),
            label: String::new(),
        };
        apply_notes_choice(&mut s, &choice);
        assert_eq!(s.ai_provider(), AiProvider::Embedded);
        assert_eq!(s.embedded_model, "qwen3.5-2b-q4_k_m");
        let choice = NotesChoice {
            provider: AiProvider::Ollama,
            value: "qwen3:8b".to_string(),
            label: String::new(),
        };
        apply_notes_choice(&mut s, &choice);
        assert_eq!(s.ai_provider(), AiProvider::Ollama);
        assert_eq!(s.summary_model, "qwen3:8b");
        let choice = NotesChoice {
            provider: AiProvider::OpenAiCompatible,
            value: "gpt-local".to_string(),
            label: String::new(),
        };
        apply_notes_choice(&mut s, &choice);
        assert_eq!(s.ai_provider(), AiProvider::OpenAiCompatible);
        assert_eq!(s.openai_model, "gpt-local");
        for (provider, model) in [
            (AiProvider::RemoteOpenAi, "remote-m"),
            (AiProvider::OpenRouter, "openai/gpt-x"),
            (AiProvider::ChatGpt, "gpt-5"),
        ] {
            let choice = NotesChoice {
                provider,
                value: model.to_string(),
                label: String::new(),
            };
            apply_notes_choice(&mut s, &choice);
            assert_eq!(notes_model_current(&s), (provider, model.to_string()));
        }
    }

    #[test]
    fn history_label_in_both_languages() {
        assert_eq!(
            history_label(3, "2026-01-02 10:00", true),
            "Versión 3 · 2026-01-02 10:00 · en uso"
        );
        let en = with_lang(Lang::En, || history_label(3, "2026-01-02 10:00", true));
        assert_eq!(en, "Version 3 · 2026-01-02 10:00 · in use");
        let en = with_lang(Lang::En, || history_label(2, "x", false));
        assert_eq!(en, "Version 2 · x");
    }

    #[test]
    fn choices_keep_values_and_translate_labels() {
        let es = context_choices();
        let en = with_lang(Lang::En, context_choices);
        assert_eq!(es.map(|(v, _)| v), en.map(|(v, _)| v));
        assert_eq!(es[2].1, "8.192 tokens");
        assert_eq!(en[2].1, "8,192 tokens");
        assert_eq!(with_lang(Lang::En, timeout_choices)[0].1, "2 minutes");
        assert_eq!(timeout_choices()[0].1, "2 minutos");
    }

    #[test]
    fn auto_hint_in_english() {
        let hint = with_lang(Lang::En, || auto_hint(ArtifactKind::Tasks));
        assert_eq!(hint, "Tasks with owner and due date");
    }
}
