//! Recording-control coordinator: the single, serialized path through which the window,
//! the system tray, the single-instance socket and the capture engine itself change the
//! state of a recording.
//!
//! Pure state machine (no I/O, time injected) so every transition is unit-tested.
//! [`crate::recording_control::ControlHub`] wraps it with the engine calls.
//!
//! Rules:
//! - Every session gets a unique, monotonic [`SessionId`]; commands carrying an older id
//!   (for example a tray menu built for the previous recording) are rejected.
//! - A state-changing command marks its transition as *pending* before the engine is
//!   called and the new phase is only confirmed when the engine answers
//!   ([`Coordinator::confirm`]).
//! - A Finish that arrives while a Pause/Resume is pending is queued and runs right after.
//! - Markers are debounced ([`MARK_DEBOUNCE`]).
//! - A failure keeps the recoverable state and remembers its cause.

use std::time::{Duration, Instant};

/// Identity of one recording session (unique and increasing within the process).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct SessionId(pub u64);

/// Confirmed state of the recording.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// No recording.
    Idle,
    /// Sources are opening; nothing is kept yet.
    Starting,
    Recording,
    Paused,
    /// Finish was confirmed: the files are being closed and saved.
    Saving,
    /// Saving failed. What was written is kept for recovery; see [`Coordinator::failure`].
    Failed,
}

/// Session-scoped recording action.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Pause,
    Resume,
    Mark,
    Finish,
}

/// Anything the window, the tray or a second launch can ask for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    /// Bring the window to the front (restore, unminimize, focus).
    Show,
    Control(SessionId, Action),
}

/// Markers closer than this to the previous one are ignored (double clicks, two menus).
pub const MARK_DEBOUNCE: Duration = Duration::from_secs(1);

/// Whether `action` for session `id` is possible in `phase` of session `current`.
pub fn allowed(current: Option<SessionId>, phase: Phase, id: SessionId, action: Action) -> bool {
    current == Some(id)
        && matches!(
            (phase, action),
            (
                Phase::Recording,
                Action::Pause | Action::Mark | Action::Finish
            ) | (Phase::Paused, Action::Resume | Action::Finish)
        )
}

/// Why a command was not run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rejection {
    /// The command belongs to another (older) session.
    Obsolete,
    /// Impossible in the current phase (for example a second Finish while saving).
    NotAllowed,
    /// Another transition is pending.
    Busy,
    /// A marker was added less than [`MARK_DEBOUNCE`] ago.
    Debounced,
}

/// What to do with a requested action.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    /// Call the engine now. Pause/Resume/Finish stay pending until [`Coordinator::confirm`].
    Execute(Action),
    /// Finish arrived during a pending Pause/Resume: it runs once that one is confirmed.
    Queued,
    Rejected(Rejection),
}

/// The coordinator state. See the module documentation.
#[derive(Debug, Clone)]
pub struct Coordinator {
    last_id: u64,
    session: Option<SessionId>,
    phase: Phase,
    pending: Option<Action>,
    queued_finish: bool,
    last_mark: Option<Instant>,
    failure: Option<String>,
    revision: u64,
}

impl Default for Coordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl Coordinator {
    pub fn new() -> Self {
        Self {
            last_id: 0,
            session: None,
            phase: Phase::Idle,
            pending: None,
            queued_finish: false,
            last_mark: None,
            failure: None,
            revision: 0,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Session the phase refers to (`None` when idle).
    pub fn session(&self) -> Option<SessionId> {
        self.session
    }

    /// Transition sent to the engine and not yet confirmed.
    pub fn pending(&self) -> Option<Action> {
        self.pending
    }

    /// A Finish waits for the pending transition.
    pub fn finish_queued(&self) -> bool {
        self.queued_finish
    }

    /// Cause of the last failure (engine refusal or failed save).
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Changes whenever the confirmed state, the pending transition or the failure
    /// changes (menus are rebuilt per revision, never toggled blindly).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn bump(&mut self) {
        self.revision += 1;
    }

    /// "Iniciar grabación": a new session starts opening its sources. `None` while
    /// another session is still active (starting, recording, paused or saving).
    pub fn begin(&mut self) -> Option<SessionId> {
        if !matches!(self.phase, Phase::Idle | Phase::Failed) {
            return None;
        }
        self.last_id += 1;
        let id = SessionId(self.last_id);
        self.session = Some(id);
        self.phase = Phase::Starting;
        self.pending = None;
        self.queued_finish = false;
        self.last_mark = None;
        self.failure = None;
        self.bump();
        Some(id)
    }

    /// The engine opened every source and started its clock.
    pub fn started(&mut self, id: SessionId) -> bool {
        if self.session != Some(id) || self.phase != Phase::Starting {
            return false;
        }
        self.phase = Phase::Recording;
        self.bump();
        true
    }

    /// Decides what to do with `action` for session `id` at time `now`. On
    /// [`Decision::Execute`] of a state change, the transition is marked pending *before*
    /// the caller touches the engine.
    pub fn request(&mut self, id: SessionId, action: Action, now: Instant) -> Decision {
        if self.session != Some(id) {
            return Decision::Rejected(Rejection::Obsolete);
        }
        if let Some(pending) = self.pending {
            let can_queue = action == Action::Finish
                && matches!(pending, Action::Pause | Action::Resume)
                && !self.queued_finish;
            if can_queue {
                self.queued_finish = true;
                self.bump();
                return Decision::Queued;
            }
            return Decision::Rejected(Rejection::Busy);
        }
        if !allowed(self.session, self.phase, id, action) {
            return Decision::Rejected(Rejection::NotAllowed);
        }
        if action == Action::Mark {
            if self
                .last_mark
                .is_some_and(|last| now.saturating_duration_since(last) < MARK_DEBOUNCE)
            {
                return Decision::Rejected(Rejection::Debounced);
            }
            self.last_mark = Some(now);
            return Decision::Execute(Action::Mark);
        }
        self.pending = Some(action);
        self.bump();
        Decision::Execute(action)
    }

    /// The engine answered `action`. On success the new phase is confirmed; on failure
    /// the previous (still recoverable) phase stays and the cause is kept. Returns the
    /// queued Finish when it must run now (it is already marked pending).
    pub fn confirm(
        &mut self,
        id: SessionId,
        action: Action,
        result: Result<(), String>,
    ) -> Option<Action> {
        if self.session != Some(id) {
            return None;
        }
        if action == Action::Mark {
            if let Err(cause) = result {
                self.failure = Some(cause);
                self.bump();
            }
            return None;
        }
        if self.pending != Some(action) {
            return None;
        }
        self.pending = None;
        match result {
            Ok(()) => {
                self.failure = None;
                self.phase = match action {
                    Action::Pause => Phase::Paused,
                    Action::Resume => Phase::Recording,
                    Action::Finish => Phase::Saving,
                    Action::Mark => self.phase,
                };
            }
            Err(cause) => self.failure = Some(cause),
        }
        self.bump();
        if std::mem::take(&mut self.queued_finish)
            && allowed(self.session, self.phase, id, Action::Finish)
        {
            self.pending = Some(Action::Finish);
            self.bump();
            return Some(Action::Finish);
        }
        None
    }

    /// The engine changed state on its own (for example it paused because every source
    /// was lost): adopt it unless a transition is pending.
    pub fn engine_reported(&mut self, id: SessionId, paused: bool) {
        if self.session != Some(id) || self.pending.is_some() {
            return;
        }
        let phase = match (self.phase, paused) {
            (Phase::Recording, true) => Phase::Paused,
            (Phase::Paused, false) => Phase::Recording,
            _ => return,
        };
        self.phase = phase;
        self.bump();
    }

    /// The audio of session `id` is saved: back to idle.
    pub fn saved(&mut self, id: SessionId) {
        if self.session == Some(id) && self.phase == Phase::Saving {
            self.reset();
        }
    }

    /// Saving session `id` failed: what was written stays for recovery.
    pub fn save_failed(&mut self, id: SessionId, cause: String) {
        if self.session == Some(id) && self.phase == Phase::Saving {
            self.phase = Phase::Failed;
            self.failure = Some(cause);
            self.bump();
        }
    }

    /// The session ended without saving (cancelled while opening, or discarded from the
    /// window; never from the tray).
    pub fn abandon(&mut self, id: SessionId) {
        if self.session == Some(id)
            && matches!(
                self.phase,
                Phase::Starting | Phase::Recording | Phase::Paused
            )
        {
            self.reset();
        }
    }

    /// The person saw the failure (closed its notice or started again).
    pub fn acknowledge_failure(&mut self) {
        if self.phase == Phase::Failed {
            self.reset();
        } else if self.failure.take().is_some() {
            self.bump();
        }
    }

    fn reset(&mut self) {
        self.session = None;
        self.phase = Phase::Idle;
        self.pending = None;
        self.queued_finish = false;
        self.last_mark = None;
        self.failure = None;
        self.bump();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recording() -> (Coordinator, SessionId, Instant) {
        let mut c = Coordinator::new();
        let id = c.begin().expect("idle coordinator starts a session");
        assert!(c.started(id));
        (c, id, Instant::now())
    }

    #[test]
    fn reject_obsolete_commands() {
        let s = |n| Some(SessionId(n));
        assert!(!allowed(
            s(8),
            Phase::Recording,
            SessionId(7),
            Action::Finish
        ));
        assert!(!allowed(s(8), Phase::Paused, SessionId(8), Action::Pause));
        assert!(allowed(s(8), Phase::Paused, SessionId(8), Action::Resume));
        assert!(!allowed(s(8), Phase::Saving, SessionId(8), Action::Finish));
        assert!(!allowed(None, Phase::Idle, SessionId(8), Action::Mark));
    }

    #[test]
    fn allowed_matrix_matches_the_tray_table() {
        let id = SessionId(1);
        let cur = Some(id);
        for action in [Action::Pause, Action::Mark, Action::Finish] {
            assert!(allowed(cur, Phase::Recording, id, action), "{action:?}");
        }
        assert!(!allowed(cur, Phase::Recording, id, Action::Resume));
        assert!(!allowed(cur, Phase::Paused, id, Action::Mark));
        for phase in [Phase::Idle, Phase::Starting, Phase::Saving, Phase::Failed] {
            for action in [Action::Pause, Action::Resume, Action::Mark, Action::Finish] {
                assert!(!allowed(cur, phase, id, action), "{phase:?} {action:?}");
            }
        }
    }

    #[test]
    fn session_ids_are_unique_and_monotonic() {
        let mut c = Coordinator::new();
        let a = c.begin().unwrap();
        assert_eq!(c.begin(), None, "one session at a time");
        c.abandon(a);
        let b = c.begin().unwrap();
        assert!(b > a);
    }

    #[test]
    fn command_for_previous_session_is_obsolete() {
        let mut c = Coordinator::new();
        let old = c.begin().unwrap();
        c.abandon(old);
        let id = c.begin().unwrap();
        c.started(id);
        let now = Instant::now();
        assert_eq!(
            c.request(old, Action::Finish, now),
            Decision::Rejected(Rejection::Obsolete)
        );
        assert_eq!(c.phase(), Phase::Recording);
    }

    #[test]
    fn nothing_runs_before_the_sources_open() {
        let mut c = Coordinator::new();
        let id = c.begin().unwrap();
        assert_eq!(c.phase(), Phase::Starting);
        assert_eq!(
            c.request(id, Action::Pause, Instant::now()),
            Decision::Rejected(Rejection::NotAllowed)
        );
    }

    #[test]
    fn pause_is_pending_until_the_engine_confirms() {
        let (mut c, id, now) = recording();
        let rev = c.revision();
        assert_eq!(
            c.request(id, Action::Pause, now),
            Decision::Execute(Action::Pause)
        );
        assert_eq!(c.pending(), Some(Action::Pause));
        assert_eq!(c.phase(), Phase::Recording, "not confirmed yet");
        assert!(c.revision() > rev);
        assert_eq!(c.confirm(id, Action::Pause, Ok(())), None);
        assert_eq!(c.phase(), Phase::Paused);
        assert_eq!(c.pending(), None);
    }

    #[test]
    fn second_command_while_pending_is_busy() {
        let (mut c, id, now) = recording();
        c.request(id, Action::Pause, now);
        assert_eq!(
            c.request(id, Action::Pause, now),
            Decision::Rejected(Rejection::Busy)
        );
        assert_eq!(
            c.request(id, Action::Mark, now),
            Decision::Rejected(Rejection::Busy)
        );
    }

    #[test]
    fn finish_during_pending_pause_is_queued_and_runs_after() {
        let (mut c, id, now) = recording();
        c.request(id, Action::Pause, now);
        assert_eq!(c.request(id, Action::Finish, now), Decision::Queued);
        assert!(c.finish_queued());
        assert_eq!(
            c.request(id, Action::Finish, now),
            Decision::Rejected(Rejection::Busy),
            "queued only once"
        );
        assert_eq!(c.confirm(id, Action::Pause, Ok(())), Some(Action::Finish));
        assert_eq!(c.phase(), Phase::Paused);
        assert_eq!(c.pending(), Some(Action::Finish));
        assert!(!c.finish_queued());
        assert_eq!(c.confirm(id, Action::Finish, Ok(())), None);
        assert_eq!(c.phase(), Phase::Saving);
    }

    #[test]
    fn queued_finish_still_runs_when_the_pause_failed() {
        let (mut c, id, now) = recording();
        c.request(id, Action::Pause, now);
        c.request(id, Action::Finish, now);
        assert_eq!(
            c.confirm(id, Action::Pause, Err("clock".into())),
            Some(Action::Finish)
        );
        assert_eq!(c.phase(), Phase::Recording);
    }

    #[test]
    fn no_double_finish_while_saving() {
        let (mut c, id, now) = recording();
        assert_eq!(
            c.request(id, Action::Finish, now),
            Decision::Execute(Action::Finish)
        );
        assert_eq!(
            c.request(id, Action::Finish, now),
            Decision::Rejected(Rejection::Busy)
        );
        c.confirm(id, Action::Finish, Ok(()));
        assert_eq!(c.phase(), Phase::Saving);
        assert_eq!(
            c.request(id, Action::Finish, now),
            Decision::Rejected(Rejection::NotAllowed)
        );
    }

    #[test]
    fn markers_are_debounced() {
        let (mut c, id, now) = recording();
        assert_eq!(
            c.request(id, Action::Mark, now),
            Decision::Execute(Action::Mark)
        );
        assert_eq!(c.pending(), None, "a marker changes no phase");
        assert_eq!(
            c.request(id, Action::Mark, now + Duration::from_millis(400)),
            Decision::Rejected(Rejection::Debounced)
        );
        assert_eq!(
            c.request(id, Action::Mark, now + MARK_DEBOUNCE),
            Decision::Execute(Action::Mark)
        );
    }

    #[test]
    fn engine_failure_keeps_the_recoverable_phase_and_the_cause() {
        let (mut c, id, now) = recording();
        c.request(id, Action::Pause, now);
        c.confirm(id, Action::Pause, Err("sin reloj".into()));
        assert_eq!(c.phase(), Phase::Recording);
        assert_eq!(c.failure(), Some("sin reloj"));
        assert_eq!(
            c.request(id, Action::Pause, now),
            Decision::Execute(Action::Pause),
            "can try again"
        );
        c.confirm(id, Action::Pause, Ok(()));
        assert_eq!(c.failure(), None);
    }

    #[test]
    fn save_failure_is_reported_until_acknowledged() {
        let (mut c, id, now) = recording();
        c.request(id, Action::Finish, now);
        c.confirm(id, Action::Finish, Ok(()));
        c.save_failed(id, "disco lleno".into());
        assert_eq!(c.phase(), Phase::Failed);
        assert_eq!(c.failure(), Some("disco lleno"));
        assert_eq!(
            c.session(),
            Some(id),
            "failure stays attached to its session"
        );
        c.acknowledge_failure();
        assert_eq!(c.phase(), Phase::Idle);
        assert!(c.begin().is_some());
    }

    #[test]
    fn a_new_session_can_start_after_a_failure() {
        let (mut c, id, now) = recording();
        c.request(id, Action::Finish, now);
        c.confirm(id, Action::Finish, Ok(()));
        c.save_failed(id, "x".into());
        let next = c.begin().expect("failure does not block recording");
        assert!(next > id);
        assert_eq!(c.failure(), None);
    }

    #[test]
    fn saved_returns_to_idle() {
        let (mut c, id, now) = recording();
        c.request(id, Action::Finish, now);
        c.confirm(id, Action::Finish, Ok(()));
        c.saved(id);
        assert_eq!(c.phase(), Phase::Idle);
        assert_eq!(c.session(), None);
    }

    #[test]
    fn stale_confirmations_are_ignored() {
        let (mut c, id, now) = recording();
        assert_eq!(c.confirm(id, Action::Pause, Ok(())), None);
        assert_eq!(c.phase(), Phase::Recording, "nothing was pending");
        c.request(id, Action::Pause, now);
        c.confirm(SessionId(id.0 + 1), Action::Pause, Ok(()));
        assert_eq!(c.pending(), Some(Action::Pause));
    }

    #[test]
    fn engine_initiated_pause_is_adopted() {
        let (mut c, id, now) = recording();
        c.engine_reported(id, true);
        assert_eq!(c.phase(), Phase::Paused);
        c.engine_reported(id, false);
        assert_eq!(c.phase(), Phase::Recording);
        c.request(id, Action::Pause, now);
        c.engine_reported(id, true);
        assert_eq!(c.pending(), Some(Action::Pause), "pending wins");
    }

    #[test]
    fn abandon_never_drops_a_saving_session() {
        let (mut c, id, now) = recording();
        c.request(id, Action::Finish, now);
        c.confirm(id, Action::Finish, Ok(()));
        c.abandon(id);
        assert_eq!(c.phase(), Phase::Saving);
    }
}
