//! Browser integration: the Ajustes → Sistema card ("Integración con el navegador"),
//! automatic start for Meet calls, and the health data of the bridge. The bridge itself
//! is in `crate::bridge`; everything here is optional and never blocks recording.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use egui_phosphor::regular as icons;

use crate::audio_devices::AppSettings;
use crate::bridge::core::BridgeSettings;
use crate::bridge::manifest::{self, InstallEnv, InstallOutcome, ManifestState};
use crate::bridge::{Bridge, BridgeShared, ListenerStatus};
use crate::health::{BridgeHealth, BridgeListenerHealth, BridgeManifestHealth};
use crate::recording_control::ControlHub;

use super::components::{self, IconTextStyle, NoticeKind};
use super::theme::*;
use super::App;

/// Origin declared for automatic recordings (one of `SOURCE_APPS`).
const MEET_SOURCE_APP: &str = "Google Meet"; // i18n-ignore

/// Result of the last "Instalar" / "Quitar" in the card.
#[derive(Debug, Clone, Default)]
pub(super) struct BridgeInstallView {
    pub message: Option<(String, NoticeKind)>,
    /// Inside the snap: the command that copies the manifest into the browsers.
    pub command: Option<String>,
}

pub(super) fn settings_of(s: &AppSettings) -> BridgeSettings {
    BridgeSettings {
        enabled: s.browser_integration,
        auto_record: s.browser_integration && s.meet_auto_record,
        terms_accepted: crate::terms::may_record(s.terms_version.as_deref()),
    }
}

/// The bridge of a new window. The listener only starts when integration is on.
pub(super) fn new_bridge(hub: &Arc<ControlHub>, settings: &AppSettings) -> Bridge {
    let port: Arc<dyn crate::bridge::AppPort> = hub.clone();
    let shared = Arc::new(BridgeShared::new(
        BridgeSettings::default(),
        port,
        Some(super::capture::db_path()),
    ));
    let mut bridge = Bridge::new(shared, scrivano_bridge_protocol::socket_path());
    bridge.apply_settings(settings_of(settings));
    bridge
}

fn seen_label(seen: std::time::SystemTime) -> String {
    let secs = seen.elapsed().unwrap_or(Duration::ZERO).as_secs();
    if secs < 60 {
        tr!(es: "La extensión está conectada.", en: "The extension is connected.").to_string()
    } else {
        let minutes = secs / 60;
        trn!(
            minutes,
            es: [
                "Última vez que se conectó la extensión: hace {minutes} minuto.",
                "Última vez que se conectó la extensión: hace {minutes} minutos."
            ],
            en: [
                "The extension last connected {minutes} minute ago.",
                "The extension last connected {minutes} minutes ago."
            ]
        )
    }
}

/// What the status line of the card says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BridgeStatus {
    Off,
    /// Checked but not saved yet.
    PendingOn,
    /// Unchecked but not saved yet.
    PendingOff,
    /// Saved as on, but the listener has not started yet.
    Starting,
    Waiting,
    Connected,
    Failed,
}

/// `saved` is the stored setting, `draft` the checkbox being edited.
fn bridge_status(saved: bool, draft: bool, listener: &ListenerStatus, seen: bool) -> BridgeStatus {
    match (saved, draft) {
        (false, true) => BridgeStatus::PendingOn,
        (true, false) => BridgeStatus::PendingOff,
        (false, false) => BridgeStatus::Off,
        (true, true) => match listener {
            ListenerStatus::Listening(_) if seen => BridgeStatus::Connected,
            ListenerStatus::Listening(_) => BridgeStatus::Waiting,
            ListenerStatus::Failed(_) => BridgeStatus::Failed,
            ListenerStatus::Off => BridgeStatus::Starting,
        },
    }
}

impl App {
    /// Applies saved settings to the bridge (starts or stops the listener).
    pub(super) fn sync_bridge_settings(&mut self) {
        self.bridge.apply_settings(settings_of(&self.settings));
    }

    /// Runs every frame: performs an automatic start the bridge asked for.
    pub(super) fn poll_bridge(&mut self) {
        let Some(auto) = self.bridge.shared.take_auto_start() else {
            return;
        };
        if self.is_recording() || !self.terms_accepted() {
            // The bridge already ignores automatic starts without accepted terms.
            return;
        }
        if self.needs_system_confirmation() {
            // An automatic start never opens a dialog: the first recording of the
            // system sound is confirmed by hand once.
            self.show_info(tr!(
                es: "Empezó una llamada de Meet. Inicia la grabación a mano esta vez para \
                     confirmar que también se graba el sonido del sistema.",
                en: "A Meet call started. Start recording by hand this time to confirm that \
                     the system sound is recorded too."
            ));
            return;
        }
        if self.precheck.title.trim().is_empty() {
            if let Some(title) = &auto.title {
                self.precheck.title = title.clone();
            }
        }
        self.precheck.source_app = super::capture::SOURCE_APPS
            .iter()
            .position(|a| *a == MEET_SOURCE_APP);
        self.bridge_auto_for = Some(auto.meet_code);
        self.begin_capture();
        if self.is_recording() {
            self.show_info(tr!(
                es: "Grabación iniciada automáticamente para la llamada de Meet. Avisa a los \
                     participantes de que se está grabando.",
                en: "Recording started automatically for the Meet call. Let the participants \
                     know it's being recorded."
            ));
        }
        self.bridge_auto_for = None;
    }

    /// Browser integration for "Estado y ayuda" (`None` while it is off).
    pub(super) fn bridge_health(&self) -> Option<BridgeHealth> {
        if !self.settings.browser_integration {
            return None;
        }
        let listener = match self.bridge.shared.listener_status() {
            ListenerStatus::Failed(reason) => BridgeListenerHealth::Failed(reason),
            ListenerStatus::Off => BridgeListenerHealth::Failed("not started".into()), // i18n-ignore
            ListenerStatus::Listening(_) => BridgeListenerHealth::Listening,
        };
        let manifests = match InstallEnv::from_env() {
            Some(env) if env.snap.is_some() => BridgeManifestHealth::CannotCheck,
            Some(env) => {
                let states = manifest::states(&env);
                let installed: Vec<String> = states
                    .iter()
                    .filter(|(_, s)| *s == ManifestState::Installed)
                    .map(|(b, _)| b.label().to_string())
                    .collect();
                if states.is_empty() {
                    BridgeManifestHealth::NoBrowser
                } else if installed.is_empty() {
                    BridgeManifestHealth::Missing
                } else {
                    BridgeManifestHealth::Installed(installed)
                }
            }
            None => BridgeManifestHealth::CannotCheck,
        };
        Some(BridgeHealth {
            listener,
            manifests,
            extension_seen: self.bridge.shared.extension_seen().is_some(),
        })
    }

    fn install_host_manifest(&mut self) {
        let Some(env) = InstallEnv::from_env() else {
            self.bridge_install.message = Some((
                tr!(
                    es: "No se encontró tu carpeta personal.",
                    en: "Your home folder was not found."
                )
                .to_string(),
                NoticeKind::Error,
            ));
            return;
        };
        let (message, command) = match manifest::install(&env) {
            InstallOutcome::Written { installed, failed } if failed.is_empty() => {
                let names = installed
                    .iter()
                    .map(|b| b.label())
                    .collect::<Vec<_>>()
                    .join(", ");
                (
                    (
                        trf!(
                            es: "Conexión instalada en: {names}. Reinicia el navegador si ya estaba abierto.",
                            en: "Connection installed in: {names}. Restart the browser if it was already open."
                        ),
                        NoticeKind::Info,
                    ),
                    None,
                )
            }
            InstallOutcome::Written { failed, .. } => {
                for (browser, error) in &failed {
                    eprintln!(
                        "[bridge] no se pudo instalar en {}: {error}",
                        browser.label()
                    );
                }
                (
                    (
                        tr!(
                            es: "No se pudo instalar la conexión en todos los navegadores.",
                            en: "Could not install the connection in every browser."
                        )
                        .to_string(),
                        NoticeKind::Error,
                    ),
                    None,
                )
            }
            InstallOutcome::NoBrowser => (
                (
                    tr!(
                        es: "No se encontró Google Chrome, Chromium, Brave ni Microsoft Edge.",
                        en: "Google Chrome, Chromium, Brave or Microsoft Edge was not found."
                    )
                    .to_string(),
                    NoticeKind::Warning,
                ),
                None,
            ),
            InstallOutcome::MissingBinary(path) => {
                eprintln!("[bridge] falta {}", path.display());
                (
                    (
                        tr!(
                            es: "Falta el programa de conexión (scrivano-bridge) junto a Scrivano.",
                            en: "The connection program (scrivano-bridge) is missing next to Scrivano."
                        )
                        .to_string(),
                        NoticeKind::Error,
                    ),
                    None,
                )
            }
            InstallOutcome::SnapCommand { command, .. } => (
                (
                    tr!(
                        es: "Scrivano no puede escribir en las carpetas del navegador desde el \
                             snap. Copia este comando y pégalo en una terminal:",
                        en: "Scrivano can't write to the browser folders from inside the snap. \
                             Copy this command and paste it into a terminal:"
                    )
                    .to_string(),
                    NoticeKind::Info,
                ),
                Some(command),
            ),
        };
        self.bridge_install = BridgeInstallView {
            message: Some(message),
            command,
        };
    }

    fn remove_host_manifest(&mut self) {
        let Some(env) = InstallEnv::from_env() else {
            return;
        };
        let snap = env.snap.is_some();
        self.bridge_install = match manifest::remove(&env) {
            Ok(_) if snap => BridgeInstallView {
                message: Some((
                    tr!(
                        es: "Para quitar la conexión del navegador, ejecuta en una terminal:",
                        en: "To remove the connection from the browser, run in a terminal:"
                    )
                    .to_string(),
                    NoticeKind::Info,
                )),
                command: Some(manifest::snap_remove_command()),
            },
            Ok(_) => BridgeInstallView {
                message: Some((
                    tr!(
                        es: "Conexión quitada de los navegadores.",
                        en: "Connection removed from the browsers."
                    )
                    .to_string(),
                    NoticeKind::Info,
                )),
                command: None,
            },
            Err(e) => {
                eprintln!("[bridge] no se pudo quitar: {e}");
                BridgeInstallView {
                    message: Some((
                        tr!(
                            es: "No se pudo quitar la conexión.",
                            en: "Could not remove the connection."
                        )
                        .to_string(),
                        NoticeKind::Error,
                    )),
                    command: None,
                }
            }
        };
    }

    /// "Integración con el navegador" card (Ajustes → Sistema).
    pub(super) fn browser_integration_card(&mut self, ui: &mut egui::Ui, s: &mut AppSettings) {
        components::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            components::card_title_help(
                ui,
                icons::BROWSER,
                tr!(es: "Integración con el navegador", en: "Browser integration"),
                tr!(
                    es: "Con la extensión de Scrivano para Chrome, Chromium, Brave o Edge, las \
                         reuniones de Google Meet se guardan con su título y sus participantes, \
                         y la transcripción muestra quién habló. El audio lo sigue grabando \
                         Scrivano; la extensión no graba nada ni usa internet. Es opcional: sin \
                         ella todo funciona igual.",
                    en: "With the Scrivano extension for Chrome, Chromium, Brave or Edge, Google \
                         Meet meetings are saved with their title and participants, and the \
                         transcript shows who spoke. Scrivano still records the audio; the \
                         extension records nothing and doesn't use the internet. It's optional: \
                         everything works the same without it."
                ),
            );
            super::terms::responsibility_callout(ui);
            ui.add_space(SPACE_8);
            components::checkbox(
                ui,
                &mut s.browser_integration,
                tr!(
                    es: "Conectar con la extensión del navegador",
                    en: "Connect with the browser extension"
                ),
            );
            ui.add_enabled_ui(s.browser_integration, |ui| {
                components::checkbox(
                    ui,
                    &mut s.meet_auto_record,
                    tr!(
                        es: "Iniciar y finalizar la grabación automáticamente en las llamadas de Meet",
                        en: "Start and finish recording automatically for Meet calls"
                    ),
                )
                .on_hover_text(tr!(
                    es: "Solo se finalizan las grabaciones que se iniciaron automáticamente.",
                    en: "Only recordings that started automatically are finished."
                ));
            });
            ui.add_space(SPACE_8);
            self.bridge_status_line(ui, s.browser_integration);
            if !self.settings.browser_integration {
                return;
            }
            ui.add_space(SPACE_12);
            components::field_label(
                ui,
                tr!(es: "Conexión con el navegador", en: "Connection with the browser"),
            );
            ui.horizontal_wrapped(|ui| {
                if components::secondary_button(
                    ui,
                    Some(icons::DOWNLOAD_SIMPLE),
                    tr!(es: "Instalar en mis navegadores", en: "Install for my browsers"),
                )
                .clicked()
                {
                    self.install_host_manifest();
                }
                if components::ghost_button(
                    ui,
                    Some(icons::TRASH),
                    tr!(es: "Quitar", en: "Remove"),
                )
                .clicked()
                {
                    self.remove_host_manifest();
                }
            });
            if let Some((text, kind)) = self.bridge_install.message.clone() {
                ui.add_space(SPACE_8);
                components::callout(ui, kind, &text);
            }
            if let Some(command) = self.bridge_install.command.clone() {
                ui.add_space(SPACE_8);
                let mut shown = command.clone();
                ui.add(
                    egui::TextEdit::multiline(&mut shown)
                        .code_editor()
                        .desired_rows(3)
                        .desired_width(ui.available_width()),
                );
                if components::secondary_button(
                    ui,
                    Some(icons::COPY),
                    tr!(es: "Copiar comando", en: "Copy command"),
                )
                .clicked()
                {
                    ui.output_mut(|o| o.copied_text = command);
                }
            }
            ui.add_space(SPACE_8);
            components::callout(
                ui,
                NoticeKind::Info,
                tr!(
                    es: "Avisa siempre a los participantes antes de grabar una reunión.",
                    en: "Always tell the participants before you record a meeting."
                ),
            );
        });
    }

    /// Listener state in words (with an icon; never colour alone). `draft_enabled` is the
    /// unsaved checkbox, so an unsaved change is reported as pending.
    fn bridge_status_line(&self, ui: &mut egui::Ui, draft_enabled: bool) {
        let p = palette(ui);
        let listener = self.bridge.shared.listener_status();
        let seen = self.bridge.shared.extension_seen();
        let status = bridge_status(
            self.settings.browser_integration,
            draft_enabled,
            &listener,
            seen.is_some(),
        );
        let (glyph, color, text) = match status {
            BridgeStatus::Off => (
                icons::PROHIBIT,
                p.text_secondary,
                tr!(es: "Desactivada.", en: "Turned off.").to_string(),
            ),
            BridgeStatus::PendingOn | BridgeStatus::Starting => (
                icons::INFO,
                p.text_secondary,
                tr!(
                    es: "Se activa al guardar los cambios.",
                    en: "Turns on when you save the changes."
                )
                .to_string(),
            ),
            BridgeStatus::PendingOff => (
                icons::INFO,
                p.text_secondary,
                tr!(
                    es: "Se desactiva al guardar los cambios.",
                    en: "Turns off when you save the changes."
                )
                .to_string(),
            ),
            BridgeStatus::Waiting => (
                icons::CIRCLE_DASHED,
                p.text_secondary,
                tr!(
                    es: "Esperando a la extensión. Ábrela en una reunión de Meet.",
                    en: "Waiting for the extension. Open it in a Meet call."
                )
                .to_string(),
            ),
            BridgeStatus::Connected => (
                icons::PLUGS_CONNECTED,
                p.action,
                seen.map(seen_label).unwrap_or_default(),
            ),
            BridgeStatus::Failed => {
                let reason = match &listener {
                    ListenerStatus::Failed(reason) => reason.clone(),
                    _ => String::new(),
                };
                (
                    icons::WARNING_CIRCLE,
                    p.warning,
                    trf!(
                        es: "No se pudo abrir la conexión ({reason}). Grabar funciona igual.",
                        en: "Could not open the connection ({reason}). Recording works the same."
                    ),
                )
            }
        };
        components::icon_text(ui, glyph, &text, IconTextStyle::meta(color));
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn unsaved_toggle_reports_the_pending_change() {
        let off = ListenerStatus::Off;
        assert_eq!(
            bridge_status(false, true, &off, false),
            BridgeStatus::PendingOn
        );
        let listening = ListenerStatus::Listening(PathBuf::from("/run/x.sock"));
        assert_eq!(
            bridge_status(true, false, &listening, true),
            BridgeStatus::PendingOff
        );
    }

    #[test]
    fn saved_state_follows_the_listener() {
        let listening = ListenerStatus::Listening(PathBuf::from("/run/x.sock"));
        assert_eq!(
            bridge_status(false, false, &ListenerStatus::Off, false),
            BridgeStatus::Off
        );
        assert_eq!(
            bridge_status(true, true, &listening, false),
            BridgeStatus::Waiting
        );
        assert_eq!(
            bridge_status(true, true, &listening, true),
            BridgeStatus::Connected
        );
        let failed = ListenerStatus::Failed("bind".into());
        assert_eq!(
            bridge_status(true, true, &failed, false),
            BridgeStatus::Failed
        );
        assert_eq!(
            bridge_status(true, true, &ListenerStatus::Off, false),
            BridgeStatus::Starting
        );
    }
}
