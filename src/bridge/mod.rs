//! Browser bridge: connects the Scrivano browser extension (Google Meet) to the app.
//!
//! Optional by design: while "Integración con el navegador" is off nothing here runs,
//! and when it is on every failure is logged and shown in Ajustes and "Estado y ayuda",
//! never raised to the recording or transcription path. See
//! `PRPs/prp-meet-browser-bridge.md`.
//!
//! - [`core`]: pure meeting state machine.
//! - [`listener`]: same-user Unix socket server fed by `scrivano-bridge`.
//! - [`manifest`]: native messaging host manifest per browser (and the snap command).

pub mod core;
pub mod listener;
pub mod manifest;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use scrivano_bridge_protocol::{ExtensionMessage, Status};

use crate::coordinator::{Action, Command, Phase, SessionId};
use crate::database::Database;
use crate::recording_control::{ControlHub, Origin, Wake};

use self::core::{AutoStart, BridgeCore, BridgeSettings, CaptureInfo, ClockReading, Effect};

/// Saturating conversion of epoch milliseconds for SQLite.
pub fn ms_to_i64(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the bridge needs from the running app (the control hub; a fake in tests).
pub trait AppPort: Send + Sync {
    fn clock(&self) -> ClockReading;
    /// Finishes a recording the bridge started (same path as the tray).
    fn finish(&self, session: SessionId);
    /// Wakes the UI so it performs a waiting automatic start.
    fn wake_for_auto_start(&self);
}

impl AppPort for ControlHub {
    fn clock(&self) -> ClockReading {
        let snapshot = self.snapshot();
        ClockReading {
            useful_secs: snapshot.elapsed_secs,
            running: snapshot.phase == Phase::Recording,
            recording: matches!(
                snapshot.phase,
                Phase::Starting | Phase::Recording | Phase::Paused | Phase::Saving
            ),
        }
    }

    fn finish(&self, session: SessionId) {
        let outcome = self.dispatch(Command::Control(session, Action::Finish), Origin::Bridge);
        eprintln!("[bridge] fin automático de la grabación: {outcome:?}");
    }

    fn wake_for_auto_start(&self) {
        // Raise: a minimized window must run `update` to start, and the person should
        // see that recording began.
        self.wake_ui(Wake::Raise);
    }
}

/// State of the socket listener, for Ajustes and "Estado y ayuda".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ListenerStatus {
    #[default]
    Off,
    Listening(PathBuf),
    /// Could not start (reason in English/technical form, shown behind details).
    Failed(String),
}

/// State shared by the listener threads and the UI.
pub struct BridgeShared {
    core: Mutex<BridgeCore>,
    app: Arc<dyn AppPort>,
    db_path: Option<PathBuf>,
    db: Mutex<Option<Database>>,
    listener: Mutex<ListenerStatus>,
    extension_seen: Mutex<Option<SystemTime>>,
    /// Last recording origin sent (see [`core::recording_since`]).
    recording_since: Mutex<Option<u64>>,
}

impl BridgeShared {
    pub fn new(settings: BridgeSettings, app: Arc<dyn AppPort>, db_path: Option<PathBuf>) -> Self {
        BridgeShared {
            core: Mutex::new(BridgeCore::new(settings)),
            app,
            db_path,
            db: Mutex::new(None),
            listener: Mutex::new(ListenerStatus::Off),
            extension_seen: Mutex::new(None),
            recording_since: Mutex::new(None),
        }
    }

    pub fn settings(&self) -> BridgeSettings {
        lock(&self.core).settings
    }

    pub fn set_settings(&self, settings: BridgeSettings) {
        lock(&self.core).set_settings(settings);
    }

    pub fn listener_status(&self) -> ListenerStatus {
        lock(&self.listener).clone()
    }

    pub fn set_listener_status(&self, status: ListenerStatus) {
        *lock(&self.listener) = status;
    }

    /// When a message from the extension last arrived (this run of the app).
    pub fn extension_seen(&self) -> Option<SystemTime> {
        *lock(&self.extension_seen)
    }

    pub fn status(&self) -> Status {
        let mut previous = lock(&self.recording_since);
        let status = lock(&self.core).status_at(self.app.clock(), now_ms(), *previous);
        *previous = status.recording_since_ms;
        status
    }

    /// A validated message from the extension.
    pub fn receive(&self, message: ExtensionMessage) {
        *lock(&self.extension_seen) = Some(SystemTime::now());
        let clock = self.app.clock();
        let effects = lock(&self.core).handle(message, now_ms(), clock);
        self.apply(effects);
    }

    /// A recording started (any origin). `auto_for`: the meet code of an automatic start.
    pub fn capture_started(
        &self,
        hub_session: SessionId,
        session_id: &str,
        auto_for: Option<String>,
    ) {
        let effects = lock(&self.core).capture_started(CaptureInfo {
            hub_session,
            session_id: session_id.to_string(),
            auto_for,
        });
        self.apply(effects);
    }

    /// A recording was finished or given up.
    pub fn capture_ended(&self, hub_session: SessionId) {
        lock(&self.core).capture_ended(hub_session);
    }

    pub fn take_auto_start(&self) -> Option<AutoStart> {
        lock(&self.core).take_auto_start()
    }

    /// Database errors are logged: meeting data is a bonus, never a reason to fail.
    fn with_db(&self, what: &str, f: impl FnOnce(&Database) -> rusqlite::Result<()>) {
        let Some(path) = &self.db_path else {
            return;
        };
        let mut guard = lock(&self.db);
        if guard.is_none() {
            match Database::open(path) {
                Ok(db) => *guard = Some(db),
                Err(e) => {
                    eprintln!("[bridge] sin base de datos ({what}): {e}");
                    return;
                }
            }
        }
        if let Some(db) = guard.as_ref() {
            if let Err(e) = f(db) {
                eprintln!("[bridge] no se pudo guardar ({what}): {e}");
            }
        }
    }

    fn apply(&self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::UpsertMeeting(record) => self.with_db("meeting", |db| {
                    crate::meeting::upsert_meeting(db.conn(), &record)
                }),
                Effect::SetParticipants { session_id, names } => self
                    .with_db("participants", |db| {
                        crate::meeting::set_participants(db.conn(), &session_id, &names)
                    }),
                Effect::SpeakerEvent {
                    session_id,
                    offset_sec,
                    names,
                } => self.with_db("speaker change", |db| {
                    crate::meeting::insert_speaker_event(db.conn(), &session_id, offset_sec, &names)
                        .map(|_| ())
                }),
                Effect::SetSelfName { session_id, name } => self.with_db("self name", |db| {
                    crate::meeting::set_self_name(db.conn(), &session_id, &name)
                }),
                Effect::MeetingEnded { session_id, at_ms } => self.with_db("meeting end", |db| {
                    crate::meeting::set_ended(db.conn(), &session_id, at_ms)
                }),
                Effect::ConsentNoticeSent {
                    session_id,
                    sent_at_ms,
                    participants,
                } => self.with_db("consent notice", |db| {
                    crate::meeting::insert_consent_notice(
                        db.conn(),
                        &session_id,
                        sent_at_ms,
                        &participants,
                    )
                    .map(|_| ())
                }),
                Effect::MomentMarked {
                    session_id,
                    offset_sec,
                    kind,
                } => self.with_db("moment", |db| {
                    crate::moments::insert_for_session(
                        db.conn(),
                        &session_id,
                        offset_sec,
                        kind,
                        crate::moments::MomentSource::Meet,
                    )
                    .map(|_| ())
                }),
                Effect::PresentationChanged {
                    session_id,
                    offset_sec,
                    presenting,
                    presenter,
                } => self.with_db("presentation", |db| {
                    crate::meeting::insert_presentation_event(
                        db.conn(),
                        &session_id,
                        offset_sec,
                        presenting,
                        presenter.as_deref(),
                    )
                    .map(|_| ())
                }),
                Effect::RequestAutoStart => self.app.wake_for_auto_start(),
                Effect::AutoStop(session) => self.app.finish(session),
            }
        }
    }
}

/// The bridge as the app holds it: shared state plus the listener while enabled.
pub struct Bridge {
    pub shared: Arc<BridgeShared>,
    listener: Option<listener::Listener>,
    socket: Option<PathBuf>,
}

impl Bridge {
    pub fn new(shared: Arc<BridgeShared>, socket: Option<PathBuf>) -> Self {
        Bridge {
            shared,
            listener: None,
            socket,
        }
    }

    /// Starts or stops the listener to match `settings`. Never fails: problems are
    /// logged and kept in [`BridgeShared::listener_status`].
    pub fn apply_settings(&mut self, settings: BridgeSettings) {
        self.shared.set_settings(settings);
        if !settings.enabled {
            if let Some(listener) = self.listener.take() {
                listener.stop();
            }
            self.shared.set_listener_status(ListenerStatus::Off);
            return;
        }
        if self.listener.is_some() {
            return;
        }
        let Some(path) = self.socket.clone() else {
            let why = "XDG_RUNTIME_DIR is not set"; // i18n-ignore
            eprintln!("[bridge] no se puede escuchar: {why}");
            self.shared
                .set_listener_status(ListenerStatus::Failed(why.into()));
            return;
        };
        match listener::start(&path, self.shared.clone()) {
            Ok(listener) => {
                eprintln!("[bridge] escuchando en {}", path.display());
                self.listener = Some(listener);
                self.shared
                    .set_listener_status(ListenerStatus::Listening(path));
            }
            Err(e) => {
                eprintln!("[bridge] no se pudo escuchar en {}: {e}", path.display());
                self.shared
                    .set_listener_status(ListenerStatus::Failed(e.to_string()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Idle;

    impl AppPort for Idle {
        fn clock(&self) -> ClockReading {
            ClockReading::default()
        }
        fn finish(&self, _: SessionId) {
            panic!("never called while disabled");
        }
        fn wake_for_auto_start(&self) {
            panic!("never called while disabled");
        }
    }

    #[test]
    fn disabled_bridge_creates_no_socket_and_does_nothing() {
        let dir = tempfile::tempdir().expect("dir");
        let socket = dir.path().join("scrivano").join("bridge.sock");
        let shared = Arc::new(BridgeShared::new(
            BridgeSettings::default(),
            Arc::new(Idle),
            Some(dir.path().join("db.sqlite")),
        ));
        let mut bridge = Bridge::new(shared.clone(), Some(socket.clone()));
        bridge.apply_settings(BridgeSettings::default());
        assert_eq!(shared.listener_status(), ListenerStatus::Off);
        assert!(!socket.exists());
        shared.capture_started(SessionId(1), "s1", None);
        shared.receive(ExtensionMessage::MeetingStarted {
            meet_code: "abc-defg-hij".into(),
            title: None,
            url: "https://meet.google.com/abc-defg-hij".into(),
            started_at: 1,
        });
        assert!(shared.take_auto_start().is_none());
        assert!(!dir.path().join("db.sqlite").exists(), "nothing persisted");
    }

    #[test]
    fn bind_failure_only_sets_a_status() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("scrivano"), b"not a folder").expect("file");
        let shared = Arc::new(BridgeShared::new(
            BridgeSettings::default(),
            Arc::new(Idle),
            None,
        ));
        let mut bridge = Bridge::new(
            shared.clone(),
            Some(dir.path().join("scrivano/bridge.sock")),
        );
        let on = BridgeSettings {
            enabled: true,
            auto_record: false,
            terms_accepted: true,
        };
        bridge.apply_settings(on);
        assert!(matches!(
            shared.listener_status(),
            ListenerStatus::Failed(_)
        ));
        let mut no_runtime = Bridge::new(shared.clone(), None);
        no_runtime.apply_settings(on);
        assert!(matches!(
            shared.listener_status(),
            ListenerStatus::Failed(_)
        ));
    }

    #[test]
    fn enabling_and_disabling_starts_and_stops_the_listener() {
        let dir = tempfile::tempdir().expect("dir");
        let socket = dir.path().join("bridge.sock");
        let shared = Arc::new(BridgeShared::new(
            BridgeSettings::default(),
            Arc::new(Idle),
            None,
        ));
        let mut bridge = Bridge::new(shared.clone(), Some(socket.clone()));
        bridge.apply_settings(BridgeSettings {
            enabled: true,
            auto_record: false,
            terms_accepted: true,
        });
        assert_eq!(
            shared.listener_status(),
            ListenerStatus::Listening(socket.clone())
        );
        assert!(socket.exists());
        bridge.apply_settings(BridgeSettings::default());
        assert_eq!(shared.listener_status(), ListenerStatus::Off);
        assert!(!socket.exists());
    }

    #[test]
    fn effects_are_persisted_with_the_capture() {
        let dir = tempfile::tempdir().expect("dir");
        let db_path = dir.path().join("db.sqlite");
        struct Recording;
        impl AppPort for Recording {
            fn clock(&self) -> ClockReading {
                ClockReading {
                    useful_secs: 12.0,
                    running: false,
                    recording: true,
                }
            }
            fn finish(&self, _: SessionId) {}
            fn wake_for_auto_start(&self) {}
        }
        let shared = BridgeShared::new(
            BridgeSettings {
                enabled: true,
                auto_record: false,
                terms_accepted: true,
            },
            Arc::new(Recording),
            Some(db_path.clone()),
        );
        shared.receive(ExtensionMessage::MeetingStarted {
            meet_code: "abc-defg-hij".into(),
            title: Some("Sync".into()),
            url: "https://meet.google.com/abc-defg-hij".into(),
            started_at: 1,
        });
        shared.capture_started(SessionId(3), "sess", None);
        shared.receive(ExtensionMessage::SpeakerChanged {
            meet_code: "abc-defg-hij".into(),
            name: Some("Ana".into()),
            at: 1,
        });
        let db = Database::open(&db_path).expect("db");
        let meeting = crate::meeting::meeting_of_session(db.conn(), "sess")
            .expect("query")
            .expect("stored");
        assert_eq!(meeting.title.as_deref(), Some("Sync"));
        shared.receive(ExtensionMessage::SpeakersChanged {
            meet_code: "abc-defg-hij".into(),
            names: vec!["Ana".into(), "Luis".into()],
            at: 1,
        });
        shared.receive(ExtensionMessage::SelfIdentified {
            meet_code: "abc-defg-hij".into(),
            name: "Gus".into(),
        });
        let events = crate::meeting::speaker_events(db.conn(), "sess").expect("events");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].offset_sec, 12.0);
        assert_eq!(events[0].names, vec!["Ana"]);
        assert_eq!(events[1].names, vec!["Ana", "Luis"]);
        let meeting = crate::meeting::meeting_of_session(db.conn(), "sess")
            .expect("query")
            .expect("stored");
        assert_eq!(meeting.self_name.as_deref(), Some("Gus"));
        shared.receive(ExtensionMessage::ConsentNoticeSent {
            meet_code: "abc-defg-hij".into(),
            sent_at: 1_765_800_000_000,
            participants: vec!["Ana".into(), "Luis".into()],
        });
        assert_eq!(
            crate::meeting::consent_notices(db.conn(), "sess").expect("notices"),
            vec![crate::meeting::ConsentNotice {
                sent_at_ms: 1_765_800_000_000,
                participants: vec!["Ana".into(), "Luis".into()],
            }]
        );
        shared.receive(ExtensionMessage::MomentMarked {
            meet_code: "abc-defg-hij".into(),
            at_ms: 1,
            kind: crate::moments::MomentKind::Task,
        });
        shared.receive(ExtensionMessage::PresentationChanged {
            meet_code: "abc-defg-hij".into(),
            at_ms: 1,
            presenting: true,
            presenter: Some("Ana".into()),
        });
        let (offset, kind, source): (f64, String, String) = db
            .conn()
            .query_row(
                "SELECT offset_sec, kind, source FROM recording_moments WHERE session_id = 'sess'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .expect("moment stored");
        assert_eq!(
            (offset, kind.as_str(), source.as_str()),
            (12.0, "task", "meet")
        );
        assert_eq!(
            crate::meeting::presentation_events(db.conn(), "sess").expect("events"),
            vec![crate::meeting::PresentationEvent {
                offset_sec: 12.0,
                presenting: true,
                presenter: Some("Ana".into()),
            }]
        );
    }
}
