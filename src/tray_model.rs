//! What the system tray shows for each recording phase: menu entries (ids, labels,
//! enabled state), icon, tooltip and whether the icon is shown at all. Pure and
//! unit-tested; `tray.rs` only renders it.

use serde::{Deserialize, Serialize};

use crate::coordinator::{Action, Command, Phase, SessionId};

/// Id of "Abrir Scrivano".
pub const SHOW_ID: &str = "scrivano.show";
/// Id of the disabled status line ("Grabando 18:42").
pub const STATUS_ID: &str = "scrivano.status";
const CONTROL_PREFIX: &str = "scrivano/";

/// When the tray icon is shown (Ajustes → Sistema).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayIconMode {
    /// Only from "Iniciar grabación" until the audio is saved (or a failure is seen).
    #[default]
    WhileRecording,
    /// Always, to open Scrivano from the panel.
    Always,
}

impl TrayIconMode {
    pub const ALL: [TrayIconMode; 2] = [TrayIconMode::WhileRecording, TrayIconMode::Always];

    pub fn label(self) -> &'static str {
        match self {
            TrayIconMode::WhileRecording => tr!(es: "Solo al grabar", en: "Only while recording"),
            TrayIconMode::Always => tr!(es: "Siempre", en: "Always"),
        }
    }
}

/// Whether the tray icon should exist. A failure is never hidden, and neither is the
/// icon while the window is hidden (it is the last way back to the window).
pub fn icon_wanted(mode: TrayIconMode, phase: Phase, window_hidden: bool) -> bool {
    mode == TrayIconMode::Always || phase != Phase::Idle || window_hidden
}

/// Badge drawn on the logo (shape, not only colour, tells them apart).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayBadge {
    /// Plain logo (idle, opening the sources).
    None,
    /// Red dot.
    Recording,
    /// Two amber bars.
    Paused,
    /// Down arrow onto a tray.
    Saving,
    /// Warning triangle.
    Failed,
}

pub fn badge(phase: Phase) -> TrayBadge {
    match phase {
        Phase::Idle | Phase::Starting => TrayBadge::None,
        Phase::Recording => TrayBadge::Recording,
        Phase::Paused => TrayBadge::Paused,
        Phase::Saving => TrayBadge::Saving,
        Phase::Failed => TrayBadge::Failed,
    }
}

/// One entry of the tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEntry {
    /// Disabled line describing the state.
    Status(String),
    Item {
        id: String,
        label: &'static str,
        enabled: bool,
    },
    Separator,
}

/// What the tray needs to know about the recording.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrayState {
    pub session: Option<SessionId>,
    pub phase: Phase,
    pub pending: Option<Action>,
    pub finish_queued: bool,
    /// Useful recorded seconds (pauses excluded).
    pub elapsed_secs: f64,
}

/// "18:42" under an hour, "1:02:05" after.
pub fn clock_text(secs: f64) -> String {
    let total = if secs.is_finite() && secs > 0.0 {
        secs as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Text of the status line (also used as tooltip).
pub fn status_text(state: &TrayState) -> String {
    let time = clock_text(state.elapsed_secs);
    match state.phase {
        Phase::Idle => "Scrivano".to_string(),
        Phase::Starting => {
            tr!(es: "Preparando la grabación…", en: "Preparing the recording…").to_string()
        }
        Phase::Recording => trf!(es: "Grabando {time}", en: "Recording {time}"),
        Phase::Paused => trf!(es: "En pausa {time}", en: "Paused {time}"),
        Phase::Saving => tr!(es: "Guardando el audio…", en: "Saving the audio…").to_string(),
        Phase::Failed => {
            tr!(es: "No se pudo guardar el audio", en: "Couldn't save the audio").to_string()
        }
    }
}

/// Id of a session-scoped menu item ("scrivano/7/pause").
pub fn control_id(session: SessionId, action: Action) -> String {
    let op = match action {
        Action::Pause => "pause",
        Action::Resume => "resume",
        Action::Mark => "mark",
        Action::Finish => "finish",
    };
    format!("{CONTROL_PREFIX}{}/{op}", session.0)
}

/// Command behind a menu item id. Unknown or malformed ids give `None`.
pub fn parse_item_id(id: &str) -> Option<Command> {
    if id == SHOW_ID {
        return Some(Command::Show);
    }
    let rest = id.strip_prefix(CONTROL_PREFIX)?;
    let (raw, op) = rest.split_once('/')?;
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let session = SessionId(raw.parse().ok()?);
    let action = match op {
        "pause" => Action::Pause,
        "resume" => Action::Resume,
        "mark" => Action::Mark,
        "finish" => Action::Finish,
        _ => return None,
    };
    Some(Command::Control(session, action))
}

/// The menu for a state. Session items carry the session id so a menu left open from a
/// previous recording can't act on the new one.
pub fn menu_entries(state: &TrayState) -> Vec<TrayEntry> {
    let show = |label| TrayEntry::Item {
        id: SHOW_ID.to_string(),
        label,
        enabled: true,
    };
    let mut entries = Vec::new();
    let (Some(session), true) = (
        state.session,
        matches!(state.phase, Phase::Recording | Phase::Paused),
    ) else {
        match state.phase {
            Phase::Idle => {}
            Phase::Failed => {
                entries.push(TrayEntry::Status(status_text(state)));
                entries.push(TrayEntry::Separator);
                entries.push(show(tr!(
                    es: "Abrir Scrivano para recuperar",
                    en: "Open Scrivano to recover",
                )));
                return entries;
            }
            _ => {
                entries.push(TrayEntry::Status(status_text(state)));
                entries.push(TrayEntry::Separator);
            }
        }
        entries.push(show(tr!(es: "Abrir Scrivano", en: "Open Scrivano")));
        return entries;
    };
    let idle = state.pending.is_none();
    let control = |action, label, enabled| TrayEntry::Item {
        id: control_id(session, action),
        label,
        enabled,
    };
    entries.push(TrayEntry::Status(status_text(state)));
    entries.push(TrayEntry::Separator);
    if state.phase == Phase::Recording {
        entries.push(control(Action::Pause, tr!(es: "Pausar", en: "Pause"), idle));
        entries.push(control(
            Action::Mark,
            tr!(es: "Añadir marcador", en: "Add marker"),
            idle,
        ));
    } else {
        entries.push(control(
            Action::Resume,
            tr!(es: "Reanudar", en: "Resume"),
            idle,
        ));
    }
    let finish_enabled = match state.pending {
        None => true,
        Some(Action::Pause | Action::Resume) => !state.finish_queued,
        Some(_) => false,
    };
    entries.push(control(
        Action::Finish,
        tr!(es: "Finalizar grabación", en: "Finish recording"),
        finish_enabled,
    ));
    entries.push(TrayEntry::Separator);
    entries.push(show(tr!(es: "Abrir Scrivano", en: "Open Scrivano")));
    entries
}

/// D-Bus name owning a registered StatusNotifierItem. Watchers list items either as a
/// bus name ("org.kde.StatusNotifierItem-12-1") or as name + path
/// (":1.98/org/ayatana/NotificationItem/x").
pub fn sni_item_bus_name(item: &str) -> &str {
    item.split_once('/').map_or(item, |(name, _)| name)
}

/// Key that changes whenever the menu structure (not the clock text) must be rebuilt.
pub fn menu_key(state: &TrayState) -> (Option<SessionId>, Phase, Option<Action>, bool) {
    (
        state.session,
        state.phase,
        state.pending,
        state.finish_queued,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(phase: Phase) -> TrayState {
        TrayState {
            session: (phase != Phase::Idle).then_some(SessionId(7)),
            phase,
            pending: None,
            finish_queued: false,
            elapsed_secs: 1122.4,
        }
    }

    fn items(entries: &[TrayEntry]) -> Vec<(String, &'static str, bool)> {
        entries
            .iter()
            .filter_map(|e| match e {
                TrayEntry::Item { id, label, enabled } => Some((id.clone(), *label, *enabled)),
                _ => None,
            })
            .collect()
    }

    fn labels(entries: &[TrayEntry]) -> Vec<&'static str> {
        items(entries).into_iter().map(|(_, l, _)| l).collect()
    }

    #[test]
    fn recording_menu_matches_the_mockup() {
        let entries = menu_entries(&state(Phase::Recording));
        assert_eq!(entries[0], TrayEntry::Status("Grabando 18:42".into()));
        assert_eq!(
            labels(&entries),
            [
                "Pausar",
                "Añadir marcador",
                "Finalizar grabación",
                "Abrir Scrivano"
            ]
        );
        let ids: Vec<String> = items(&entries).into_iter().map(|(id, _, _)| id).collect();
        assert_eq!(
            ids,
            [
                "scrivano/7/pause",
                "scrivano/7/mark",
                "scrivano/7/finish",
                SHOW_ID
            ]
        );
        assert!(items(&entries).iter().all(|(_, _, enabled)| *enabled));
    }

    #[test]
    fn menu_and_status_follow_english() {
        crate::i18n::with_lang(crate::i18n::Lang::En, || {
            let entries = menu_entries(&state(Phase::Recording));
            assert_eq!(entries[0], TrayEntry::Status("Recording 18:42".into()));
            assert_eq!(
                labels(&entries),
                ["Pause", "Add marker", "Finish recording", "Open Scrivano"]
            );
            assert_eq!(TrayIconMode::Always.label(), "Always");
        });
    }

    #[test]
    fn paused_menu_offers_resume_and_finish() {
        let entries = menu_entries(&state(Phase::Paused));
        assert_eq!(entries[0], TrayEntry::Status("En pausa 18:42".into()));
        assert_eq!(
            labels(&entries),
            ["Reanudar", "Finalizar grabación", "Abrir Scrivano"]
        );
    }

    #[test]
    fn saving_menu_only_opens_the_app() {
        let entries = menu_entries(&state(Phase::Saving));
        assert_eq!(labels(&entries), ["Abrir Scrivano"]);
        assert!(!items(&entries)
            .iter()
            .any(|(id, _, _)| id.ends_with("/finish")));
    }

    #[test]
    fn failure_menu_opens_to_recover() {
        let entries = menu_entries(&state(Phase::Failed));
        assert_eq!(labels(&entries), ["Abrir Scrivano para recuperar"]);
        assert_eq!(items(&entries)[0].0, SHOW_ID);
    }

    #[test]
    fn idle_menu_is_just_open() {
        assert_eq!(
            menu_entries(&state(Phase::Idle)),
            vec![TrayEntry::Item {
                id: SHOW_ID.into(),
                label: "Abrir Scrivano",
                enabled: true
            }]
        );
    }

    #[test]
    fn pending_pause_disables_controls_but_finish_can_queue() {
        let mut s = state(Phase::Recording);
        s.pending = Some(Action::Pause);
        let enabled: Vec<bool> = items(&menu_entries(&s)).iter().map(|i| i.2).collect();
        assert_eq!(enabled, [false, false, true, true]);
        s.finish_queued = true;
        let enabled: Vec<bool> = items(&menu_entries(&s)).iter().map(|i| i.2).collect();
        assert_eq!(enabled, [false, false, false, true]);
    }

    #[test]
    fn pending_finish_disables_every_control() {
        let mut s = state(Phase::Recording);
        s.pending = Some(Action::Finish);
        let enabled: Vec<bool> = items(&menu_entries(&s)).iter().map(|i| i.2).collect();
        assert_eq!(enabled, [false, false, false, true]);
    }

    #[test]
    fn ids_round_trip() {
        let id = SessionId(42);
        for action in [Action::Pause, Action::Resume, Action::Mark, Action::Finish] {
            assert_eq!(
                parse_item_id(&control_id(id, action)),
                Some(Command::Control(id, action))
            );
        }
        assert_eq!(parse_item_id(SHOW_ID), Some(Command::Show));
    }

    #[test]
    fn malformed_ids_are_ignored() {
        for bad in [
            "",
            STATUS_ID,
            "scrivano/",
            "scrivano//pause",
            "scrivano/x/pause",
            "scrivano/-1/pause",
            "scrivano/+1/pause",
            "scrivano/1/discard",
            "scrivano/1/pause/extra",
            "other/1/pause",
            "scrivano/99999999999999999999999/pause",
        ] {
            assert_eq!(parse_item_id(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn icon_visibility_follows_the_setting() {
        assert!(!icon_wanted(
            TrayIconMode::WhileRecording,
            Phase::Idle,
            false
        ));
        assert!(icon_wanted(TrayIconMode::Always, Phase::Idle, false));
        assert!(
            icon_wanted(TrayIconMode::WhileRecording, Phase::Idle, true),
            "hidden window keeps its way back"
        );
        for phase in [
            Phase::Starting,
            Phase::Recording,
            Phase::Paused,
            Phase::Saving,
            Phase::Failed,
        ] {
            assert!(
                icon_wanted(TrayIconMode::WhileRecording, phase, false),
                "{phase:?}"
            );
        }
    }

    #[test]
    fn each_phase_has_its_badge() {
        assert_eq!(badge(Phase::Recording), TrayBadge::Recording);
        assert_eq!(badge(Phase::Paused), TrayBadge::Paused);
        assert_eq!(badge(Phase::Saving), TrayBadge::Saving);
        assert_eq!(badge(Phase::Failed), TrayBadge::Failed);
        assert_eq!(badge(Phase::Idle), TrayBadge::None);
    }

    #[test]
    fn clock_text_formats() {
        assert_eq!(clock_text(0.0), "00:00");
        assert_eq!(clock_text(-3.0), "00:00");
        assert_eq!(clock_text(f64::NAN), "00:00");
        assert_eq!(clock_text(59.9), "00:59");
        assert_eq!(clock_text(3725.0), "1:02:05");
    }

    #[test]
    fn menu_key_ignores_the_clock() {
        let a = state(Phase::Recording);
        let mut b = a;
        b.elapsed_secs += 10.0;
        assert_eq!(menu_key(&a), menu_key(&b));
        b.phase = Phase::Paused;
        assert_ne!(menu_key(&a), menu_key(&b));
    }

    #[test]
    fn sni_items_resolve_to_their_bus_name() {
        assert_eq!(
            sni_item_bus_name("org.kde.StatusNotifierItem-12-1"),
            "org.kde.StatusNotifierItem-12-1"
        );
        assert_eq!(
            sni_item_bus_name(":1.98/org/ayatana/NotificationItem/livepatch"),
            ":1.98"
        );
        assert_eq!(sni_item_bus_name(":1.7/StatusNotifierItem"), ":1.7");
    }

    #[test]
    fn mode_round_trips_in_settings() {
        #[derive(Serialize, Deserialize)]
        struct S {
            m: TrayIconMode,
        }
        let text = toml::to_string(&S {
            m: TrayIconMode::WhileRecording,
        })
        .unwrap();
        assert!(text.contains("while_recording"));
        let back: S = toml::from_str("m = \"always\"").unwrap();
        assert_eq!(back.m, TrayIconMode::Always);
    }
}
