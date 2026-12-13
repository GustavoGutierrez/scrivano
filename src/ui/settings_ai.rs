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
const CONTEXT_CHOICES: [(u32, &str); 5] = [
    (0, "Automático (lo que indique el modelo)"),
    (4_096, "4.096 tokens (equipos con poca memoria)"),
    (8_192, "8.192 tokens"),
    (16_384, "16.384 tokens"),
    (32_768, "32.768 tokens (reuniones largas, más memoria)"),
];

/// "Tiempo máximo por petición" choices, in seconds.
const TIMEOUT_CHOICES: [(u64, &str); 5] = [
    (120, "2 minutos"),
    (300, "5 minutos"),
    (600, "10 minutos"),
    (900, "15 minutos"),
    (1_800, "30 minutos"),
];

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
        ui.label(meta(ui, format!("Funciona en: {}.", load.device_label())));
        if load.fell_back_to_cpu {
            ui.label(meta(
                ui,
                "La tarjeta gráfica dio un error, así que se usa el procesador.",
            ));
        }
    }
    // About three quarters of a word per token in Spanish.
    let words = (test.tokens_per_second * 0.75).round().max(1.0);
    ui.label(meta(
        ui,
        format!(
            "Escribe unas {words:.0} palabras por segundo ({:.0} tokens/s).",
            test.tokens_per_second
        ),
    ));
    ui.add(egui::Label::new(meta(ui, format!("Respuesta de prueba: «{}»", test.text))).wrap(true));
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

/// Combo with the installed models, a size/advice label per row and the advice of
/// the chosen one underneath.
fn model_picker(ui: &mut egui::Ui, id: &str, current: &mut String, models: &[InstalledModel]) {
    let width = components::field_width(ui);
    let shown = if current.is_empty() {
        "Elige un modelo".to_string()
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
                ModelAdvice::Recommended => " · recomendado",
                ModelAdvice::Cloud => " · en la nube",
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
            "Este modelo no aparece entre los instalados. Pulsa «Probar conexión».",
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
                "Proveedor de IA",
                "Quién escribe los títulos, resúmenes, tareas y decisiones. Todo se hace en \
                 este equipo: nada sale a internet.",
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
        });
        let provider = draft.settings.ai_provider();
        self.sx.draft = Some(draft);
        ui.add_space(SPACE_16);
        match provider {
            AiProvider::Embedded => self.render_embedded_ai(ui),
            AiProvider::Ollama => self.render_ollama_cards(ui),
            AiProvider::OpenAiCompatible => self.render_openai_server(ui),
        }
        ui.add_space(SPACE_16);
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
                "IA integrada",
                "Scrivano ejecuta el modelo en tu equipo, sin Ollama y sin internet. Se \
                 descarga una vez; usa la tarjeta gráfica si la hay y, si no, el procesador. \
                 Cuando no se usa, libera la memoria.",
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
                    &format!(
                        "Descarga «{}» (o elige otro modelo) para crear resúmenes, tareas y \
                         decisiones.",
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
                "Funcionamiento",
                "«Probar» carga el modelo y escribe una frase corta para medir la velocidad \
                 en tu equipo.",
            );
            components::checkbox(
                ui,
                &mut draft.settings.embedded_cpu_only,
                body("Usar solo el procesador (sin tarjeta gráfica)"),
            );
            ui.label(meta(
                ui,
                "Actívalo solo si la tarjeta gráfica da problemas: es más lento.",
            ));
            ui.add_space(SPACE_12);
            let testing = self.sx.ai_test.is_some();
            ui.horizontal(|ui| {
                let tip = if chosen_path.is_some() {
                    "Mide cuánto tarda la IA integrada en este equipo"
                } else {
                    "Descarga antes el modelo elegido"
                };
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, "Probar")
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
                        "Cargando el modelo y escribiendo una frase de prueba…",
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
                self.sx.ai_test_result = Some(Err("No se pudo iniciar la prueba.".to_string()));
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
                "Servidor local",
                "Un servidor de IA que ya tengas en este equipo con la API de OpenAI \
                 (llama-server, LM Studio…). Por privacidad solo se aceptan direcciones de \
                 este equipo.",
            );
            let width = components::field_width(ui);
            components::field_label(ui, "Dirección");
            components::text_input(ui, &mut s.openai_host, width);
            if !llm::is_loopback_host(s.openai_host.trim()) && !s.openai_host.trim().is_empty() {
                let p = palette(ui);
                let style = IconTextStyle::meta(ui.visuals().text_color()).icon_color(p.warning);
                components::icon_text(
                    ui,
                    icons::WARNING,
                    "Esta dirección no es de este equipo: no se usará. Escribe 127.0.0.1 o \
                     localhost.",
                    style,
                );
            }
            ui.add_space(SPACE_8);
            components::field_label(ui, "Puerto");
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
                        "Escribe un número entre 1 y 65535.",
                        style,
                    );
                }
            }
            ui.add_space(SPACE_8);
            components::field_label_help(
                ui,
                "Clave (opcional)",
                "Solo si tu servidor la pide (por ejemplo, llama-server con --api-key).",
            );
            components::password_input(ui, &mut s.openai_api_key, width);
            ui.add_space(SPACE_12);
            let checking = self.sx.server_check.is_some();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, "Probar conexión")
                            .icon(icons::PLUGS)
                            .enabled(!checking && s.openai_port > 0)
                            .tooltip("Comprueba que el servidor responde y lista sus modelos"),
                    )
                    .clicked()
                {
                    let config = ServerConfig {
                        host: s.openai_host.clone(),
                        port: s.openai_port,
                        api_key: s.openai_api_key.clone(),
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
                    let text = format!(
                        "Conectado con el servidor: {} modelos disponibles.",
                        check.models.len()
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
            components::field_label(ui, "Modelo");
            if listed.is_empty() {
                components::text_input(ui, &mut s.openai_model, width);
                ui.label(meta(
                    ui,
                    "Pulsa «Probar conexión» para ver los modelos del servidor.",
                ));
            } else {
                let shown = if s.openai_model.is_empty() {
                    "Elige un modelo".to_string()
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
                "IA local",
                "Ollama es un programa gratuito que ejecuta IA en tu equipo. Es opcional: \
                 crea notas, tareas y decisiones sin enviar nada a internet.",
            );
            let p = palette(ui);
            if self.ollama_available {
                components::status_badge(ui, "Ollama disponible", p.action);
            } else {
                components::status_badge(ui, "Ollama no responde", p.warning);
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
                });
            }
            ui.add_space(SPACE_12);
            components::checkbox(ui, &mut s.ollama_enabled, body("Usar la IA local"));
            ui.add_space(SPACE_16);
            components::field_label_help(
                ui,
                "Modelo",
                "Se recomiendan modelos de 7B o más y sin «razonamiento» (thinking): \
                 entienden mejor las tareas y decisiones y responden antes.",
            );
            if models.is_empty() {
                ui.label(body_secondary(
                    ui,
                    "No se conocen modelos instalados. Pulsa «Probar conexión».",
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
                "Conexión",
                "Solo cámbialo si Ollama funciona en otro puerto o en otro equipo.",
            );
            let width = components::field_width(ui);
            components::field_label(ui, "Dirección");
            components::text_input(ui, &mut s.ollama_host, width);
            ui.add_space(SPACE_8);
            components::field_label(ui, "Puerto");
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
                        "Escribe un número entre 1 y 65535.",
                        style,
                    );
                }
            }
            ui.add_space(SPACE_12);
            let testing = self.sx.connection.is_some();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, "Probar conexión")
                            .icon(icons::PLUGS)
                            .enabled(!testing && s.ollama_port > 0)
                            .tooltip("Comprueba que Ollama responde y lista sus modelos"),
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
                        .map(|v| format!(" (versión {v})"))
                        .unwrap_or_default();
                    let text = format!(
                        "Conectado con Ollama{version}: {} modelos instalados.",
                        check.models.len()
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
                "Rendimiento",
                "Si tu equipo tiene poca memoria o la IA tarda demasiado, baja el tamaño del \
                 contexto: las reuniones largas se procesan por partes.",
            );
            let width = components::field_width(ui);
            components::field_label(ui, "Tamaño del contexto");
            let current = CONTEXT_CHOICES
                .iter()
                .find(|(v, _)| *v == s.ollama_context)
                .map_or_else(
                    || format!("{} tokens", s.ollama_context),
                    |(_, l)| l.to_string(),
                );
            let mut chosen = None;
            components::combo_box(ui, "ollama_context", body(current), width, |ui| {
                for (value, label) in CONTEXT_CHOICES {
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
            components::field_label(ui, "Tiempo máximo por petición");
            let current = TIMEOUT_CHOICES
                .iter()
                .find(|(v, _)| *v == s.ollama_timeout_secs)
                .map_or_else(
                    || format!("{} s", s.ollama_timeout_secs),
                    |(_, l)| l.to_string(),
                );
            let mut chosen = None;
            components::combo_box(ui, "ollama_timeout", body(current), width, |ui| {
                for (value, label) in TIMEOUT_CHOICES {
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
                "Si una petición tarda más, se detiene y puedes reintentarla.",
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
                "Al terminar cada grabación",
                "Cuando el texto está listo, la IA local crea estos resultados sola. Los demás \
                 puedes pedirlos cuando quieras desde cada grabación.",
            );
            if !s.ollama_enabled {
                components::callout(
                    ui,
                    NoticeKind::Info,
                    "La IA local está desactivada: no se creará nada automáticamente. \
                     Actívala en «IA (Ollama)».",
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
                "Cada resultado tarda un poco: con menos casillas, terminan antes.",
            ));
        });
        ui.add_space(SPACE_16);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::SPARKLE,
                "Modelo para notas y resúmenes",
                "Puedes usar un modelo más grande para las notas que para corregir el texto. \
                 Si no está instalado, se usa el modelo de «IA (Ollama)».",
            );
            if models.is_empty() {
                ui.label(body_secondary(
                    ui,
                    "No se conocen modelos instalados. Pulsa «Probar conexión» en «IA (Ollama)».",
                ));
            } else {
                model_picker(ui, "summary_model_settings", &mut s.summary_model, &models);
            }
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
                "Instrucciones para la IA",
                "Cada tipo de resultado tiene unas instrucciones y un mensaje. Al guardar un \
                 cambio, los resultados hechos antes se marcan como desactualizados y puedes \
                 volver a crearlos.",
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
                    components::status_badge(ui, "Personalizado", p.warning);
                }
                ui.label(meta(ui, format!("Versión {}", self.prompts.version(kind))));
            });
            ui.add_space(SPACE_8);
            components::field_label_help(
                ui,
                "Instrucciones",
                "Qué debe hacer la IA y cómo responder. La transcripción nunca va aquí.",
            );
            ui.add_sized(
                egui::vec2(ui.available_width(), PROMPT_EDITOR_HEIGHT * 2.0),
                egui::TextEdit::multiline(&mut text.system).font(editor_font()),
            );
            ui.add_space(SPACE_12);
            components::field_label_help(
                ui,
                "Mensaje",
                "Lo que se envía junto a las instrucciones. Debe incluir {fragmentos} una vez: \
                 ahí va la transcripción.",
            );
            ui.add_sized(
                egui::vec2(ui.available_width(), PROMPT_EDITOR_HEIGHT),
                egui::TextEdit::multiline(&mut text.user).font(editor_font()),
            );
            ui.add_space(SPACE_8);
            let vars = prompts::VARIABLES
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
                    ActionButton::new(ButtonKind::Secondary, "Restaurar original")
                        .icon(icons::ARROW_COUNTER_CLOCKWISE)
                        .enabled(!original)
                        .tooltip("Pone las instrucciones de Scrivano (se aplica al guardar)"),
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
                "Historial",
                "Las versiones guardadas de este prompt (las últimas 20). «Usar esta versión» \
                 la copia en el editor; se aplica al guardar.",
            );
            if history.is_empty() {
                ui.label(body_secondary(
                    ui,
                    "Todavía no has cambiado este prompt: se usa el original (versión 1).",
                ));
            }
            for version in history.iter().rev() {
                ui.add_space(SPACE_4);
                ui.horizontal(|ui| {
                    let current = version.version == self.prompts.version(kind);
                    let label = if current {
                        format!(
                            "Versión {} · {} · en uso",
                            version.version, version.saved_at
                        )
                    } else {
                        format!("Versión {} · {}", version.version, version.saved_at)
                    };
                    let style = IconTextStyle::body(ui.visuals().text_color())
                        .icon_color(palette(ui).text_secondary);
                    components::icon_text(ui, icons::FILE_TEXT, &label, style)
                        .on_hover_text(truncate_ui_text(&version.text.system, 300));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let same = *text == version.text;
                        if ui
                            .add(
                                ActionButton::new(ButtonKind::Ghost, "Usar esta versión")
                                    .enabled(!same)
                                    .tooltip("Copia esta versión en el editor"),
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

/// Tooltip of each automatic result.
fn auto_hint(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Executive => "Resumen corto con lo más importante",
        ArtifactKind::Complete => "Resumen por capítulos con alternativas y riesgos",
        ArtifactKind::Tasks => "Tareas con responsable y fecha",
        ArtifactKind::Decisions => "Decisiones tomadas y pendientes",
        _ => "Resultado creado con la IA local",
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
    if components::checkbox(ui, &mut allowed, body("Permitir un proveedor remoto")).changed() {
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
            "Con esto, el texto de tus reuniones puede salir de este equipo hacia la dirección \
             de arriba. Antes de cada envío verás el proveedor, el modelo y el texto exacto, y \
             podrás negarte. Nada se reenvía solo.",
        );
        ui.add_space(SPACE_8);
        ui.horizontal(|ui| {
            if components::danger_button(ui, None, "Sí, permitirlo").clicked() {
                s.ollama_remote_allowed = true;
                *confirm = false;
            }
            if components::ghost_button(ui, None, "Cancelar").clicked() {
                *confirm = false;
            }
        });
    } else if !local && !s.ollama_remote_allowed {
        ui.label(meta(
            ui,
            "Esta dirección no es de este equipo: no se podrá guardar hasta que permitas un \
             proveedor remoto.",
        ));
    } else {
        ui.label(meta(
            ui,
            "Los modelos «cloud» de Ollama nunca se usan sin un proveedor remoto permitido.",
        ));
    }
}
