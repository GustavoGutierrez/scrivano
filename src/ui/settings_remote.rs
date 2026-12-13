//! Ajustes → IA for providers outside this computer: a remote OpenAI-compatible server,
//! OpenRouter and the ChatGPT plan. Also the key field of the local server.
//!
//! * Keys and sessions go to the keyring right away (never to the draft or
//!   `settings.toml`); the settings keep only the account name, saved at once.
//! * A remote host must be confirmed before any text is sent there ("the transcript text
//!   will be sent to <host>"); the confirmation is part of the draft, like the other
//!   settings, and every send still asks first.
//! * Every network task runs on a background thread; results arrive through channels
//!   polled once per frame ([`App::poll_remote_tasks`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui;
use egui_phosphor::regular as icons;

use crate::audio_devices::AppSettings;
use crate::credentials::{
    self, StoreLocation, ACCOUNT_CHATGPT, ACCOUNT_LOCAL_SERVER, ACCOUNT_OPENROUTER,
};
use crate::notebook::chatgpt::{self, Endpoints, Session, SignInRequest};
use crate::notebook::remote::{self, OPENROUTER_BASE_URL};
use crate::oauth::{self, SIGN_IN_TIMEOUT};
use crate::settings_store::AiProvider;

use super::components::{self, ActionButton, ButtonKind, IconTextStyle, NoticeKind};
use super::settings::{poll, Pending};
use super::theme::*;
use super::{truncate_ui_text, App};

/// Which key field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeySlot {
    Local,
    Remote,
    OpenRouter,
}

/// What a finished background task changes in the settings.
enum Done {
    KeySaved {
        slot: KeySlot,
        account: String,
        location: StoreLocation,
    },
    KeyRemoved(KeySlot),
    OpenRouterSignedIn(StoreLocation),
    ChatGptSignedIn {
        client_id: String,
        location: StoreLocation,
    },
    ChatGptSignedOut {
        revoked: bool,
    },
}

/// A running credential task and, for sign-ins, its cancel flag.
type Task = (Receiver<Result<Done, String>>, Option<Arc<AtomicBool>>);

/// State of the remote-provider cards.
#[derive(Default)]
pub(super) struct RemoteUi {
    local_key: String,
    remote_key: String,
    openrouter_key: String,
    /// One credential task at a time (save, remove, sign-in, sign-out).
    task: Option<Task>,
    /// Last outcome, shown under the field it belongs to.
    message: Option<(Topic, Result<String, String>)>,
    /// Host waiting for "Yes, send to <host>".
    confirm_host: Option<String>,
    models: Pending<Result<Vec<String>, String>>,
    models_result: Option<(AiProvider, Result<Vec<String>, String>)>,
    models_for: Option<AiProvider>,
}

/// Where a message belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Topic {
    Key(KeySlot),
    SignIn,
}

impl RemoteUi {
    fn key_buffer(&mut self, slot: KeySlot) -> &mut String {
        match slot {
            KeySlot::Local => &mut self.local_key,
            KeySlot::Remote => &mut self.remote_key,
            KeySlot::OpenRouter => &mut self.openrouter_key,
        }
    }

    fn busy(&self) -> bool {
        self.task.is_some()
    }
}

/// The settings field that names the keyring account of `slot`.
fn key_ref(s: &mut AppSettings, slot: KeySlot) -> &mut String {
    match slot {
        KeySlot::Local => &mut s.openai_key_ref,
        KeySlot::Remote => &mut s.remote_key_ref,
        KeySlot::OpenRouter => &mut s.openrouter_key_ref,
    }
}

/// Approves `host` for sending text (no duplicates).
pub(super) fn approve_host(s: &mut AppSettings, host: &str) {
    if !s
        .remote_approved_hosts
        .iter()
        .any(|h| h.eq_ignore_ascii_case(host))
    {
        s.remote_approved_hosts.push(host.to_ascii_lowercase());
    }
}

/// Withdraws the approval of `host`.
pub(super) fn revoke_host(s: &mut AppSettings, host: &str) {
    s.remote_approved_hosts
        .retain(|h| !h.eq_ignore_ascii_case(host));
}

/// Where the meeting text goes with the provider of `s`, in one sentence.
pub(super) fn destination_text(s: &AppSettings) -> String {
    match s.ai_provider() {
        AiProvider::Embedded | AiProvider::Ollama | AiProvider::OpenAiCompatible => {
            if s.ai_provider() == AiProvider::Ollama
                && !crate::notebook::llm::is_loopback_host(&s.ollama_host)
            {
                let host = s.ollama_host.trim().to_string();
                return trf!(
                    es: "El texto de las reuniones va a: {host} (fuera de este equipo).",
                    en: "Meeting text goes to: {host} (outside this computer)."
                );
            }
            tr!(
                es: "El texto de las reuniones no sale de este equipo.",
                en: "Meeting text stays on this computer."
            )
            .to_string()
        }
        AiProvider::RemoteOpenAi => match remote::parse_base_url(&s.remote_base_url) {
            Ok(base) => {
                let host = base.host().to_string();
                trf!(
                    es: "El texto de las reuniones va a: {host} (fuera de este equipo).",
                    en: "Meeting text goes to: {host} (outside this computer)."
                )
            }
            Err(_) => tr!(
                es: "Escribe la dirección del servidor remoto.",
                en: "Enter the remote server's address."
            )
            .to_string(),
        },
        AiProvider::OpenRouter => tr!(
            es: "El texto de las reuniones va a: openrouter.ai y al proveedor del modelo \
             (fuera de este equipo).",
            en: "Meeting text goes to: openrouter.ai and the model's provider (outside this \
             computer)."
        )
        .to_string(),
        AiProvider::ChatGpt => tr!(
            es: "El texto de las reuniones va a: OpenAI (api.openai.com), con tu plan de \
             ChatGPT (fuera de este equipo).",
            en: "Meeting text goes to: OpenAI (api.openai.com), with your ChatGPT plan \
             (outside this computer)."
        )
        .to_string(),
    }
}

/// "Where the text goes" line under the provider list.
pub(super) fn destination_line(ui: &mut egui::Ui, s: &AppSettings) {
    let p = palette(ui);
    let (glyph, color) = if s.ai_provider().is_remote() {
        (icons::GLOBE, p.warning)
    } else {
        (icons::LOCK_SIMPLE, p.action)
    };
    let style = IconTextStyle::body(ui.visuals().text_color()).icon_color(color);
    components::icon_text(ui, glyph, &destination_text(s), style);
}

/// The privacy notice at the top of every remote card.
fn privacy_notice(ui: &mut egui::Ui, text: &str) {
    components::callout(ui, NoticeKind::Warning, text);
    ui.add_space(SPACE_12);
}

fn ok_line(ui: &mut egui::Ui, text: &str) {
    let p = palette(ui);
    let style = IconTextStyle::meta(ui.visuals().text_color()).icon_color(p.action);
    components::icon_text(ui, icons::CHECK_CIRCLE, text, style);
}

fn warning_line(ui: &mut egui::Ui, text: &str) {
    let p = palette(ui);
    let style = IconTextStyle::meta(ui.visuals().text_color()).icon_color(p.warning);
    components::icon_text(ui, icons::WARNING, text, style);
}

/// Model combo from a list, or a text field when there is no list yet.
/// A finished model list with the provider that asked for it. The provider is only
/// taken when the reply is there: frames before it must keep it.
fn finished_models<T>(
    done: Option<T>,
    models_for: &mut Option<AiProvider>,
) -> Option<(AiProvider, T)> {
    let result = done?;
    models_for.take().map(|provider| (provider, result))
}

fn model_field(ui: &mut egui::Ui, id: &str, current: &mut String, listed: &[String]) {
    let width = components::field_width(ui);
    components::field_label(ui, tr!(es: "Modelo", en: "Model"));
    if listed.is_empty() {
        components::text_input(ui, current, width);
        ui.label(meta(
            ui,
            tr!(
                es: "Pulsa «Cargar modelos» para elegirlo de la lista, o escribe su nombre.",
                en: "Press \"Load models\" to choose it from the list, or type its name."
            ),
        ));
        return;
    }
    let shown = if current.trim().is_empty() {
        tr!(es: "Elige un modelo", en: "Choose a model").to_string()
    } else {
        truncate_ui_text(current, 48)
    };
    let mut picked = None;
    components::combo_box(ui, id, body(shown), width, |ui| {
        for name in listed {
            if components::combo_option(ui, name == current, body(truncate_ui_text(name, 60)))
                .clicked()
            {
                picked = Some(name.clone());
            }
        }
    });
    if let Some(name) = picked {
        *current = name;
    }
}

/// Confirmation that meeting text may go to `host`. Returns nothing: it edits the
/// draft's approved hosts.
fn host_consent(ui: &mut egui::Ui, s: &mut AppSettings, host: &str, confirm: &mut Option<String>) {
    let approved = s
        .remote_approved_hosts
        .iter()
        .any(|h| h.eq_ignore_ascii_case(host));
    if approved {
        ui.horizontal(|ui| {
            ok_line(
                ui,
                &trf!(
                    es: "Permitido enviar texto a {host}.",
                    en: "Sending text to {host} is allowed."
                ),
            );
            if components::ghost_button(ui, None, tr!(es: "Retirar permiso", en: "Withdraw"))
                .on_hover_text(tr!(
                    es: "No se enviará nada más a este servidor",
                    en: "Nothing more will be sent to this server"
                ))
                .clicked()
            {
                revoke_host(s, host);
            }
        });
        return;
    }
    if confirm.as_deref() == Some(host) {
        components::callout(
            ui,
            NoticeKind::Warning,
            &trf!(
                es: "El texto de la transcripción se enviará a {host}. Antes de cada envío \
                 verás el proveedor, el modelo y el texto exacto, y podrás negarte. Nada se \
                 reenvía solo.",
                en: "The transcript text will be sent to {host}. Before each send you will see \
                 the provider, the model and the exact text, and you can say no. Nothing is \
                 resent on its own."
            ),
        );
        ui.add_space(SPACE_8);
        ui.horizontal(|ui| {
            let label = trf!(es: "Sí, enviar a {host}", en: "Yes, send to {host}");
            if components::danger_button(ui, None, &label).clicked() {
                approve_host(s, host);
                *confirm = None;
            }
            if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel")).clicked() {
                *confirm = None;
            }
        });
        return;
    }
    warning_line(
        ui,
        &trf!(
            es: "Todavía no has permitido enviar texto a {host}.",
            en: "You have not allowed sending text to {host} yet."
        ),
    );
    ui.add_space(SPACE_4);
    if components::secondary_button(
        ui,
        Some(icons::SHIELD_CHECK),
        &trf!(es: "Permitir enviar a {host}…", en: "Allow sending to {host}…"),
    )
    .clicked()
    {
        *confirm = Some(host.to_string());
    }
}

impl App {
    /// Applies `change` to the settings, the draft and its baseline, and saves now
    /// (used for key references, which must not wait for "Guardar cambios").
    pub(super) fn persist_now(&mut self, change: impl Fn(&mut AppSettings)) {
        change(&mut self.settings);
        if let Some(draft) = self.sx.draft.as_mut() {
            change(&mut draft.baseline);
            change(&mut draft.settings);
        }
        if let Err(e) = self.settings.save() {
            eprintln!("[settings] could not save: {e}");
        }
    }

    /// Picks up finished key, sign-in and model tasks. Returns `true` while busy.
    pub(super) fn poll_remote_tasks(&mut self) -> bool {
        let mut busy = false;
        let mut done = None;
        busy |= poll(&mut self.sx.remote.models, &mut done);
        if let Some(finished) = finished_models(done, &mut self.sx.remote.models_for) {
            self.sx.remote.models_result = Some(finished);
        }
        let Some((rx, _)) = &self.sx.remote.task else {
            return busy;
        };
        let outcome = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => Err(tr!(
                es: "La operación se detuvo sin resultado.",
                en: "The operation stopped without a result."
            )
            .to_string()),
        };
        self.sx.remote.task = None;
        let (topic, message) = match outcome {
            Ok(Done::KeySaved {
                slot,
                account,
                location,
            }) => {
                self.sx.remote.key_buffer(slot).clear();
                self.persist_now(|s| *key_ref(s, slot) = account.clone());
                (Topic::Key(slot), Ok(location.describe()))
            }
            Ok(Done::KeyRemoved(slot)) => {
                self.persist_now(|s| key_ref(s, slot).clear());
                (
                    Topic::Key(slot),
                    Ok(tr!(es: "Clave eliminada.", en: "Key removed.").to_string()),
                )
            }
            Ok(Done::OpenRouterSignedIn(location)) => {
                self.persist_now(|s| s.openrouter_key_ref = ACCOUNT_OPENROUTER.to_string());
                (
                    Topic::Key(KeySlot::OpenRouter),
                    Ok(trf!(
                        es: "Sesión iniciada en OpenRouter. {where_}",
                        en: "Signed in to OpenRouter. {where_}",
                        where_ = location.describe()
                    )),
                )
            }
            Ok(Done::ChatGptSignedIn {
                client_id,
                location,
            }) => {
                self.persist_now(|s| {
                    s.chatgpt_session_ref = ACCOUNT_CHATGPT.to_string();
                    s.chatgpt_client_id = client_id.clone();
                });
                (Topic::SignIn, Ok(location.describe()))
            }
            Ok(Done::ChatGptSignedOut { revoked }) => {
                self.persist_now(|s| s.chatgpt_session_ref.clear());
                let text = if revoked {
                    tr!(es: "Sesión cerrada.", en: "Signed out.")
                } else {
                    tr!(
                        es: "Sesión cerrada en este equipo, pero no se pudo confirmar con \
                         OpenAI. Puedes desconectar Scrivano en los ajustes de ChatGPT.",
                        en: "Signed out on this computer, but OpenAI could not confirm it. You \
                         can disconnect Scrivano in ChatGPT's settings."
                    )
                };
                (Topic::SignIn, Ok(text.to_string()))
            }
            Err(reason) => {
                let topic = match self.settings.ai_provider() {
                    AiProvider::ChatGpt => Topic::SignIn,
                    AiProvider::OpenRouter => Topic::Key(KeySlot::OpenRouter),
                    AiProvider::RemoteOpenAi => Topic::Key(KeySlot::Remote),
                    _ => Topic::Key(KeySlot::Local),
                };
                (topic, Err(reason))
            }
        };
        self.sx.remote.message = Some((topic, message));
        busy
    }

    fn start_task(
        &mut self,
        cancel: Option<Arc<AtomicBool>>,
        work: impl FnOnce() -> Result<Done, String> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        self.sx.remote.task = Some((rx, cancel));
        self.sx.remote.message = None;
    }

    fn show_message(&self, ui: &mut egui::Ui, topic: Topic) {
        match &self.sx.remote.message {
            Some((t, Ok(text))) if *t == topic => ok_line(ui, text),
            Some((t, Err(text))) if *t == topic => {
                components::callout(ui, NoticeKind::Error, text);
            }
            _ => {}
        }
    }

    /// Key field: password input, "Guardar clave" and "Quitar clave". `account` is
    /// `None` while the address is not valid (the key is bound to the host).
    pub(super) fn key_field(
        &mut self,
        ui: &mut egui::Ui,
        slot: KeySlot,
        account: Option<String>,
        saved: bool,
    ) {
        let width = components::field_width(ui);
        let busy = self.sx.remote.busy();
        if saved {
            ok_line(
                ui,
                &trf!(
                    es: "Hay una clave guardada. {where_}",
                    en: "A key is saved. {where_}",
                    where_ = self.credentials.location().describe()
                ),
            );
            ui.add_space(SPACE_4);
        }
        components::password_input(ui, self.sx.remote.key_buffer(slot), width);
        ui.add_space(SPACE_8);
        let typed = !self.sx.remote.key_buffer(slot).trim().is_empty();
        let mut save = false;
        let mut remove = false;
        ui.horizontal(|ui| {
            let label = if saved {
                tr!(es: "Reemplazar clave", en: "Replace key")
            } else {
                tr!(es: "Guardar clave", en: "Save key")
            };
            save = ui
                .add(
                    ActionButton::new(ButtonKind::Secondary, label)
                        .icon(icons::KEY)
                        .enabled(typed && account.is_some() && !busy)
                        .tooltip(tr!(
                            es: "La guarda en el llavero del sistema, nunca en los ajustes",
                            en: "Stores it in the system keyring, never in the settings"
                        )),
                )
                .clicked();
            if saved {
                remove = ui
                    .add(
                        ActionButton::new(
                            ButtonKind::Danger,
                            tr!(es: "Quitar clave", en: "Remove key"),
                        )
                        .icon(icons::TRASH)
                        .enabled(!busy)
                        .tooltip(tr!(
                            es: "La borra de este equipo",
                            en: "Deletes it from this computer"
                        )),
                    )
                    .clicked();
            }
            if busy {
                ui.spinner();
            }
        });
        if account.is_none() {
            ui.label(meta(
                ui,
                tr!(
                    es: "Escribe primero una dirección válida: la clave queda ligada a ese \
                     servidor.",
                    en: "Enter a valid address first: the key stays bound to that server."
                ),
            ));
        }
        self.show_message(ui, Topic::Key(slot));
        if save {
            if let Some(account) = account {
                let secret = self.sx.remote.key_buffer(slot).trim().to_string();
                let creds = self.credentials.clone();
                self.start_task(None, move || {
                    creds
                        .save_now(&account, &secret)
                        .map(|location| Done::KeySaved {
                            slot,
                            account: account.clone(),
                            location,
                        })
                        .map_err(|e| e.to_string())
                });
            }
        } else if remove {
            let account = {
                let s = &self.settings;
                match slot {
                    KeySlot::Local => s.openai_key_ref.clone(),
                    KeySlot::Remote => s.remote_key_ref.clone(),
                    KeySlot::OpenRouter => s.openrouter_key_ref.clone(),
                }
            };
            let creds = self.credentials.clone();
            self.start_task(None, move || {
                creds
                    .remove_now(&account)
                    .map(|()| Done::KeyRemoved(slot))
                    .map_err(|e| e.to_string())
            });
        }
    }

    /// "Cargar modelos" for the provider in use.
    fn load_models_button(&mut self, ui: &mut egui::Ui, provider: AiProvider, enabled: bool) {
        let loading = self.sx.remote.models.is_some();
        let mut clicked = false;
        ui.horizontal(|ui| {
            clicked = ui
                .add(
                    ActionButton::new(
                        ButtonKind::Secondary,
                        tr!(es: "Cargar modelos", en: "Load models"),
                    )
                    .icon(icons::LIST_BULLETS)
                    .enabled(enabled && !loading)
                    .tooltip(tr!(
                        es: "Pide la lista de modelos. No envía texto de reuniones",
                        en: "Asks for the list of models. Sends no meeting text"
                    )),
                )
                .clicked();
            if loading {
                ui.spinner();
            }
        });
        match &self.sx.remote.models_result {
            Some((for_provider, Err(reason))) if *for_provider == provider => {
                components::callout(ui, NoticeKind::Error, reason);
            }
            Some((for_provider, Ok(models))) if *for_provider == provider => {
                if models.is_empty() {
                    components::callout(
                        ui,
                        NoticeKind::Warning,
                        tr!(
                            es: "El servicio respondió, pero sin modelos que se puedan usar con \
                                 esta cuenta. Escribe el nombre del modelo a mano o vuelve a \
                                 iniciar sesión.",
                            en: "The service answered, but with no models this account can use. \
                                 Type the model name or sign in again."
                        ),
                    );
                } else {
                    let count = models.len();
                    ui.label(meta(
                        ui,
                        trn!(
                            count,
                            es: ["{count} modelo disponible.", "{count} modelos disponibles."],
                            en: ["{count} model available.", "{count} models available."]
                        ),
                    ));
                }
            }
            _ => {}
        }
        if !clicked {
            return;
        }
        let (tx, rx) = mpsc::channel();
        match provider {
            AiProvider::ChatGpt => {
                let creds = self.credentials.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(chatgpt_models(&creds));
                });
            }
            _ => {
                let draft = self
                    .sx
                    .draft
                    .as_ref()
                    .map(|d| d.settings.clone())
                    .unwrap_or_else(|| self.settings.clone());
                let config = remote::config_for(&draft, &self.credentials);
                std::thread::spawn(move || {
                    let _ = tx.send(remote::check_remote(&config).map_err(|e| e.to_string()));
                });
            }
        }
        self.sx.remote.models = Some(rx);
        self.sx.remote.models_for = Some(provider);
        self.sx.remote.models_result = None;
    }

    /// Models listed for `provider` by the last "Cargar modelos".
    pub(super) fn listed_models(&self, provider: AiProvider) -> Vec<String> {
        match &self.sx.remote.models_result {
            Some((p, Ok(models))) if *p == provider => models.clone(),
            _ => Vec::new(),
        }
    }

    // ── Cards ────────────────────────────────────────────────────────────────

    /// "Servidor remoto (compatible con OpenAI)".
    pub(super) fn render_remote_server(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let s = &mut draft.settings;
        let mut key_slot: Option<(Option<String>, bool)> = None;
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::GLOBE,
                tr!(es: "Servidor remoto", en: "Remote server"),
                tr!(
                    es: "Cualquier servicio con la API de chat de OpenAI, a través de https y \
                     con tu clave de API.",
                    en: "Any service with OpenAI's chat API, over https and with your API key."
                ),
            );
            privacy_notice(
                ui,
                tr!(
                    es: "Con este proveedor, el texto de tus reuniones sale de este equipo hacia \
                     el servidor que indiques. Úsalo solo con un servicio de confianza.",
                    en: "With this provider, the text of your meetings leaves this computer for \
                     the server you enter. Use it only with a service you trust."
                ),
            );
            let width = components::field_width(ui);
            components::field_label_help(
                ui,
                tr!(es: "Dirección de la API", en: "API address"),
                tr!(
                    es: "La dirección base, por ejemplo https://api.ejemplo.com/v1. Fuera de \
                     este equipo solo se acepta https.",
                    en: "The base address, for example https://api.example.com/v1. Outside \
                     this computer only https is accepted."
                ),
            );
            components::text_input(ui, &mut s.remote_base_url, width);
            let base = remote::parse_base_url(&s.remote_base_url);
            match &base {
                Err(e) if !s.remote_base_url.trim().is_empty() => warning_line(ui, &e.to_string()),
                _ => {}
            }
            ui.add_space(SPACE_8);
            if let Ok(base) = &base {
                if !base.is_loopback() {
                    host_consent(ui, s, base.host(), &mut self.sx.remote.confirm_host);
                    ui.add_space(SPACE_12);
                }
            }
            let account = base
                .as_ref()
                .ok()
                .map(|b| credentials::remote_account(b.host()));
            let saved = account
                .as_ref()
                .is_some_and(|a| *a == s.remote_key_ref && self.credentials.cached(a).is_some());
            key_slot = Some((account, saved));
        });
        self.sx.draft = Some(draft);
        // The key field and the model list need `&mut self` (outside the draft borrow).
        ui.add_space(SPACE_12);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(
                ui,
                icons::KEY,
                tr!(es: "Clave de API y modelo", en: "API key and model"),
            );
            if let Some((account, saved)) = key_slot.take() {
                components::field_label(ui, tr!(es: "Clave de API", en: "API key"));
                self.key_field(ui, KeySlot::Remote, account, saved);
            }
            ui.add_space(SPACE_12);
            let valid = self
                .sx
                .draft
                .as_ref()
                .is_some_and(|d| remote::parse_base_url(&d.settings.remote_base_url).is_ok());
            self.load_models_button(ui, AiProvider::RemoteOpenAi, valid);
            let listed = self.listed_models(AiProvider::RemoteOpenAi);
            if let Some(draft) = self.sx.draft.as_mut() {
                ui.add_space(SPACE_8);
                model_field(
                    ui,
                    "remote_model",
                    &mut draft.settings.remote_model,
                    &listed,
                );
            }
        });
    }

    /// "OpenRouter": sign-in (OAuth PKCE) or API key, and the model.
    pub(super) fn render_openrouter(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.sx.draft.take() else {
            return;
        };
        let host = remote::parse_base_url(OPENROUTER_BASE_URL)
            .map(|b| b.host().to_string())
            .unwrap_or_default();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::GLOBE,
                "OpenRouter",
                tr!(
                    es: "Un servicio que da acceso a muchos modelos con una sola cuenta.",
                    en: "A service that gives access to many models with one account."
                ),
            );
            privacy_notice(
                ui,
                tr!(
                    es: "Con OpenRouter, el texto de tus reuniones sale de este equipo hacia \
                     OpenRouter y hacia el proveedor del modelo que elijas.",
                    en: "With OpenRouter, the text of your meetings leaves this computer for \
                     OpenRouter and for the provider of the model you choose."
                ),
            );
            host_consent(
                ui,
                &mut draft.settings,
                &host,
                &mut self.sx.remote.confirm_host,
            );
        });
        let saved_ref = draft.settings.openrouter_key_ref.clone();
        self.sx.draft = Some(draft);
        let saved = !saved_ref.is_empty() && self.credentials.cached(&saved_ref).is_some();
        ui.add_space(SPACE_12);
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title(
                ui,
                icons::KEY,
                tr!(es: "Acceso a tu cuenta", en: "Access to your account"),
            );
            let signing_in = self
                .sx
                .remote
                .task
                .as_ref()
                .is_some_and(|(_, c)| c.is_some());
            ui.horizontal(|ui| {
                let label = if saved {
                    tr!(es: "Volver a iniciar sesión", en: "Sign in again")
                } else {
                    tr!(es: "Iniciar sesión con OpenRouter", en: "Sign in with OpenRouter")
                };
                let start = ui
                    .add(
                        ActionButton::new(ButtonKind::Secondary, label)
                            .icon(icons::SIGN_IN)
                            .enabled(!self.sx.remote.busy())
                            .tooltip(tr!(
                                es: "Abre el navegador para autorizar a Scrivano. La clave \
                                 vuelve a este equipo y se guarda en el llavero",
                                en: "Opens the browser to authorize Scrivano. The key comes \
                                 back to this computer and is stored in the keyring"
                            )),
                    )
                    .clicked();
                if signing_in {
                    ui.spinner();
                    if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel"))
                        .clicked()
                    {
                        if let Some((_, Some(cancel))) = &self.sx.remote.task {
                            cancel.store(true, Ordering::SeqCst);
                        }
                    }
                }
                if start {
                    let cancel = Arc::new(AtomicBool::new(false));
                    let flag = cancel.clone();
                    let creds = self.credentials.clone();
                    self.start_task(Some(cancel), move || {
                        let key = oauth::openrouter_sign_in(
                            OPENROUTER_BASE_URL,
                            &crate::system_open::open_sign_in_page,
                            &flag,
                            SIGN_IN_TIMEOUT,
                        )
                        .map_err(|e| e.to_string())?;
                        creds
                            .save_now(ACCOUNT_OPENROUTER, &key)
                            .map(Done::OpenRouterSignedIn)
                            .map_err(|e| e.to_string())
                    });
                }
            });
            if signing_in {
                ui.label(meta(
                    ui,
                    tr!(
                        es: "Esperando a que autorices a Scrivano en el navegador (como mucho \
                         5 minutos)…",
                        en: "Waiting for you to authorize Scrivano in the browser (5 minutes \
                         at most)…"
                    ),
                ));
            }
            ui.add_space(SPACE_12);
            components::field_label_help(
                ui,
                tr!(es: "O pega una clave de API", en: "Or paste an API key"),
                tr!(
                    es: "Las claves se crean en openrouter.ai, en «Keys».",
                    en: "Keys are created on openrouter.ai, under \"Keys\"."
                ),
            );
            self.key_field(
                ui,
                KeySlot::OpenRouter,
                Some(ACCOUNT_OPENROUTER.to_string()),
                saved,
            );
            ui.add_space(SPACE_12);
            self.load_models_button(ui, AiProvider::OpenRouter, true);
            let listed = self.listed_models(AiProvider::OpenRouter);
            if let Some(draft) = self.sx.draft.as_mut() {
                ui.add_space(SPACE_8);
                model_field(
                    ui,
                    "openrouter_model",
                    &mut draft.settings.openrouter_model,
                    &listed,
                );
            }
        });
    }

    /// "Tu plan de ChatGPT": Continue with ChatGPT, plan indicator, model, sign-out.
    pub(super) fn render_chatgpt(&mut self, ui: &mut egui::Ui) {
        let session = self
            .credentials
            .cached(ACCOUNT_CHATGPT)
            .filter(|_| !self.settings.chatgpt_session_ref.is_empty())
            .and_then(|s| Session::from_json(s.expose()));
        let busy = self.sx.remote.busy();
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::CHAT_CIRCLE,
                "ChatGPT",
                tr!(
                    es: "Usa tu plan de ChatGPT (Go, Plus, Pro o Business) en lugar de una clave \
                     de API, con el inicio de sesión oficial de OpenAI para apps de código \
                     abierto.",
                    en: "Uses your ChatGPT plan (Go, Plus, Pro or Business) instead of an API \
                     key, with OpenAI's official sign-in for open-source apps."
                ),
            );
            privacy_notice(
                ui,
                tr!(
                    es: "Con este proveedor, el texto de tus reuniones sale de este equipo hacia \
                     OpenAI y cuenta para el uso de tu plan de ChatGPT. Es independiente de \
                     Scrivano, que es gratuito.",
                    en: "With this provider, the text of your meetings leaves this computer for \
                     OpenAI and counts toward your ChatGPT plan usage. It is separate from \
                     Scrivano, which is free."
                ),
            );
            let signing_in = self
                .sx
                .remote
                .task
                .as_ref()
                .is_some_and(|(_, c)| c.is_some());
            match &session {
                None => {
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                ActionButton::new(
                                    ButtonKind::Secondary,
                                    tr!(es: "Continuar con ChatGPT", en: "Continue with ChatGPT"),
                                )
                                .icon(icons::SIGN_IN)
                                .enabled(!busy)
                                .tooltip(tr!(
                                    es: "Abre el navegador para iniciar sesión en ChatGPT",
                                    en: "Opens the browser to sign in to ChatGPT"
                                )),
                            )
                            .clicked()
                        {
                            self.start_chatgpt_sign_in();
                        }
                        if signing_in {
                            ui.spinner();
                            if components::ghost_button(ui, None, tr!(es: "Cancelar", en: "Cancel"))
                                .clicked()
                            {
                                if let Some((_, Some(cancel))) = &self.sx.remote.task {
                                    cancel.store(true, Ordering::SeqCst);
                                }
                            }
                        }
                    });
                    if signing_in {
                        ui.label(meta(
                            ui,
                            tr!(
                                es: "Esperando a que inicies sesión en el navegador (como mucho \
                                 5 minutos)…",
                                en: "Waiting for you to sign in in the browser (5 minutes at \
                                 most)…"
                            ),
                        ));
                    }
                }
                Some(session) => {
                    let who = session
                        .email
                        .clone()
                        .unwrap_or_else(|| tr!(es: "tu cuenta", en: "your account").to_string());
                    ok_line(
                        ui,
                        &trf!(es: "Sesión iniciada como {who}.", en: "Signed in as {who}."),
                    );
                    ui.add_space(SPACE_8);
                    if !self.settings.chatgpt_welcome_seen {
                        components::callout(
                            ui,
                            NoticeKind::Info,
                            tr!(
                                es: "El uso que cumpla los requisitos en esta app consume tu \
                                 plan de ChatGPT. Gestiona el uso en los ajustes de ChatGPT.",
                                en: "Eligible usage in this app uses your ChatGPT plan. Manage \
                                 usage in your ChatGPT settings."
                            ),
                        );
                        ui.add_space(SPACE_4);
                        if components::secondary_button(
                            ui,
                            None,
                            tr!(es: "Entendido", en: "Got it"),
                        )
                        .clicked()
                        {
                            self.persist_now(|s| s.chatgpt_welcome_seen = true);
                        }
                        ui.add_space(SPACE_8);
                    }
                    if session.plan_enabled() {
                        ui.horizontal(|ui| {
                            let p = palette(ui);
                            let style =
                                IconTextStyle::body(ui.visuals().text_color()).icon_color(p.info);
                            components::icon_text(
                                ui,
                                icons::INFO,
                                tr!(es: "Usando el plan de ChatGPT", en: "Using ChatGPT plan"),
                                style,
                            );
                            if components::ghost_button(
                                ui,
                                Some(icons::ARROW_SQUARE_OUT),
                                tr!(es: "Gestionar uso", en: "Manage usage"),
                            )
                            .on_hover_text(chatgpt::USAGE_URL)
                            .clicked()
                            {
                                crate::system_open::open_url_in_background(chatgpt::USAGE_URL);
                            }
                        });
                    } else {
                        components::callout(
                            ui,
                            NoticeKind::Warning,
                            tr!(
                                es: "Tu cuenta no autorizó usar el plan en Scrivano, así que no \
                                 se enviará nada. Vuelve a iniciar sesión y acepta el uso del \
                                 plan, o elige otro proveedor.",
                                en: "Your account did not authorize using the plan in Scrivano, \
                                 so nothing will be sent. Sign in again and accept plan usage, \
                                 or choose another provider."
                            ),
                        );
                    }
                    ui.add_space(SPACE_8);
                    ui.horizontal(|ui| {
                        if components::secondary_button(
                            ui,
                            Some(icons::SIGN_IN),
                            tr!(es: "Volver a iniciar sesión", en: "Sign in again"),
                        )
                        .clicked()
                            && !busy
                        {
                            self.start_chatgpt_sign_in();
                        }
                        if ui
                            .add(
                                ActionButton::new(
                                    ButtonKind::Danger,
                                    tr!(es: "Cerrar sesión", en: "Sign out"),
                                )
                                .icon(icons::SIGN_OUT)
                                .enabled(!busy)
                                .tooltip(tr!(
                                    es: "Revoca el acceso de Scrivano y borra la sesión de este \
                                     equipo",
                                    en: "Revokes Scrivano's access and deletes the session from \
                                     this computer"
                                )),
                            )
                            .clicked()
                        {
                            let creds = self.credentials.clone();
                            let session = session.clone();
                            self.start_task(None, move || {
                                let revoked =
                                    chatgpt::revoke(&Endpoints::default(), &session).is_ok();
                                creds
                                    .remove_now(ACCOUNT_CHATGPT)
                                    .map(|()| Done::ChatGptSignedOut { revoked })
                                    .map_err(|e| e.to_string())
                            });
                        }
                    });
                    ui.add_space(SPACE_12);
                    self.load_models_button(ui, AiProvider::ChatGpt, session.plan_enabled());
                    let listed = self.listed_models(AiProvider::ChatGpt);
                    if let Some(draft) = self.sx.draft.as_mut() {
                        ui.add_space(SPACE_8);
                        model_field(
                            ui,
                            "chatgpt_model",
                            &mut draft.settings.chatgpt_model,
                            &listed,
                        );
                    }
                }
            }
            self.show_message(ui, Topic::SignIn);
        });
    }

    fn start_chatgpt_sign_in(&mut self) {
        // The opaque id of this computer is created once and kept.
        if self.settings.chatgpt_host_id.is_empty() {
            match chatgpt::new_host_id() {
                Ok(id) => self.persist_now(|s| s.chatgpt_host_id = id.clone()),
                Err(e) => {
                    self.sx.remote.message = Some((Topic::SignIn, Err(e.to_string())));
                    return;
                }
            }
        }
        let request = SignInRequest {
            saved_client_id: Some(self.settings.chatgpt_client_id.trim().to_string())
                .filter(|c| !c.is_empty()),
            host_id: self.settings.chatgpt_host_id.clone(),
            login_hint: None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let creds = self.credentials.clone();
        self.start_task(Some(cancel), move || {
            let session = chatgpt::sign_in(
                &Endpoints::default(),
                &request,
                &crate::system_open::open_sign_in_page,
                &flag,
                SIGN_IN_TIMEOUT,
            )
            .map_err(|e| e.to_string())?;
            let location = creds
                .save_now(ACCOUNT_CHATGPT, &session.to_json())
                .map_err(|e| e.to_string())?;
            Ok(Done::ChatGptSignedIn {
                client_id: session.client_id,
                location,
            })
        });
    }

    /// The optional key of the local server (`ACCOUNT_LOCAL_SERVER`).
    pub(super) fn local_server_key_field(&mut self, ui: &mut egui::Ui) {
        let saved = !self.settings.openai_key_ref.is_empty()
            && self
                .credentials
                .cached(&self.settings.openai_key_ref)
                .is_some();
        self.key_field(
            ui,
            KeySlot::Local,
            Some(ACCOUNT_LOCAL_SERVER.to_string()),
            saved,
        );
    }
}

/// The plan's models, refreshing the session first when it is about to expire.
fn chatgpt_models(creds: &credentials::Credentials) -> Result<Vec<String>, String> {
    let endpoints = Endpoints::default();
    let mut session = chatgpt::usable_session(creds).map_err(|e| e.to_string())?;
    if session.needs_refresh(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    ) {
        session = chatgpt::refresh(&endpoints, &session).map_err(|e| e.to_string())?;
        creds
            .save_now(ACCOUNT_CHATGPT, &session.to_json())
            .map_err(|e| e.to_string())?;
    }
    chatgpt::list_models(&endpoints, &session).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with_lang, Lang};

    #[test]
    fn a_model_list_still_belongs_to_its_provider_after_frames_without_reply() {
        let mut models_for = Some(AiProvider::ChatGpt);
        // Frames before the reply arrives must not forget who asked.
        for _ in 0..3 {
            let none: Option<Result<Vec<String>, String>> = None;
            assert_eq!(finished_models(none, &mut models_for), None);
        }
        let reply: Option<Result<Vec<String>, String>> = Some(Ok(vec!["gpt-6.2-sol".to_string()]));
        assert_eq!(
            finished_models(reply, &mut models_for),
            Some((AiProvider::ChatGpt, Ok(vec!["gpt-6.2-sol".to_string()])))
        );
        assert_eq!(models_for, None);
    }

    #[test]
    fn hosts_are_approved_once_and_can_be_withdrawn() {
        let mut s = AppSettings::default();
        approve_host(&mut s, "API.example.com");
        approve_host(&mut s, "api.example.com");
        assert_eq!(s.remote_approved_hosts, ["api.example.com"]);
        revoke_host(&mut s, "api.EXAMPLE.com");
        assert!(s.remote_approved_hosts.is_empty());
    }

    #[test]
    fn the_destination_says_where_text_goes_in_both_languages() {
        let mut s = AppSettings {
            ai_provider: Some(AiProvider::Embedded),
            ..AppSettings::default()
        };
        assert_eq!(
            destination_text(&s),
            "El texto de las reuniones no sale de este equipo."
        );
        s.ai_provider = Some(AiProvider::RemoteOpenAi);
        s.remote_base_url = "https://api.example.com/v1".into();
        assert!(destination_text(&s).contains("api.example.com"));
        let en = with_lang(Lang::En, || destination_text(&s));
        assert_eq!(
            en,
            "Meeting text goes to: api.example.com (outside this computer)."
        );
        s.ai_provider = Some(AiProvider::OpenRouter);
        assert!(destination_text(&s).contains("openrouter.ai"));
        s.ai_provider = Some(AiProvider::ChatGpt);
        assert!(destination_text(&s).contains("api.openai.com"));
    }

    #[test]
    fn key_references_point_to_the_right_setting() {
        let mut s = AppSettings::default();
        *key_ref(&mut s, KeySlot::Remote) = "remote:a".into();
        *key_ref(&mut s, KeySlot::OpenRouter) = "openrouter".into();
        *key_ref(&mut s, KeySlot::Local) = "openai-local".into();
        assert_eq!(s.remote_key_ref, "remote:a");
        assert_eq!(s.openrouter_key_ref, "openrouter");
        assert_eq!(s.openai_key_ref, "openai-local");
    }
}
