//! `ControlHub`: the one entry point for recording control shared by the window, the
//! tray menu and a second launch (single instance). It runs the [`Coordinator`] and
//! calls the engine *outside* its lock, so the order is:
//!
//! 1. lock → [`Coordinator::request`] marks the transition pending → unlock
//! 2. engine call (pause/resume/mark/final cut), from whatever thread sent the command
//! 3. lock → [`Coordinator::confirm`] with the engine's answer → unlock
//!
//! A command arriving during step 2 sees the pending transition (a Finish is queued).
//! Pause, Resume and Mark only touch the shared clock, so they work even while eframe
//! does not run `update` (minimized window). Finish freezes the audio at the click and
//! leaves closing the files to the UI thread ([`ControlHub::take_finalize`]).

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use crate::capture::engine::EngineShared;
use crate::coordinator::{Action, Command, Coordinator, Decision, Phase, Rejection, SessionId};
use crate::tray_model::{TrayIconMode, TrayState};

/// What the hub needs from a live capture. Implemented by the engine's shared state.
pub trait RecorderControl: Send + Sync {
    fn pause(&self) -> Result<(), String>;
    fn resume(&self) -> Result<(), String>;
    /// Adds a marker; returns its useful time in seconds.
    fn mark(&self) -> Result<f64, String>;
    /// Freezes the recording at its end (Finish). The files are closed afterwards.
    fn cut(&self) -> Result<(), String>;
    /// Useful recorded seconds (pauses excluded).
    fn useful_secs(&self) -> f64;
}

impl RecorderControl for EngineShared {
    fn pause(&self) -> Result<(), String> {
        EngineShared::pause(self).map(|_| ()).ok_or_else(|| {
            tr!(es: "La grabación no estaba en marcha.", en: "The recording wasn't running.")
                .to_string()
        })
    }

    fn resume(&self) -> Result<(), String> {
        if EngineShared::resume(self) {
            Ok(())
        } else {
            Err(
                tr!(es: "La grabación no estaba en pausa.", en: "The recording wasn't paused.")
                    .to_string(),
            )
        }
    }

    fn mark(&self) -> Result<f64, String> {
        if self.is_started() {
            Ok(EngineShared::mark(self, None))
        } else {
            Err(tr!(
                es: "La grabación todavía no ha empezado.",
                en: "The recording hasn't started yet.",
            )
            .to_string())
        }
    }

    fn cut(&self) -> Result<(), String> {
        self.final_cut();
        Ok(())
    }

    fn useful_secs(&self) -> f64 {
        EngineShared::useful_secs(self)
    }
}

/// Who sent a command (decides how the UI is woken up).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// The window itself (its `update` is running).
    Window,
    /// The tray menu (any thread).
    Tray,
    /// A second launch of Scrivano.
    Instance,
    /// The browser extension (a Meet call ended; only recordings it started).
    Bridge,
}

/// How to wake the UI thread.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wake {
    /// Repaint soon (state changed).
    Repaint,
    /// The UI must run even if the window is minimized (show it, close the files).
    Raise,
}

pub type Waker = Box<dyn Fn(Wake) + Send + Sync>;

/// Result of a dispatched command (for feedback in the window).
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done,
    Marked(f64),
    Queued,
    Shown,
    Rejected(Rejection),
    Failed(String),
}

/// Copy of the hub state for drawing (no lock held while drawing).
#[derive(Clone, Debug)]
pub struct HubSnapshot {
    pub session: Option<SessionId>,
    pub phase: Phase,
    pub pending: Option<Action>,
    pub finish_queued: bool,
    pub failure: Option<String>,
    pub revision: u64,
    pub elapsed_secs: f64,
    /// Last marker (useful seconds) and when it was added.
    pub last_mark: Option<(f64, Instant)>,
    pub tray_mode: TrayIconMode,
    pub tray_verified: bool,
    /// The window was hidden (only done while the tray icon is verified).
    pub window_hidden: bool,
}

impl HubSnapshot {
    pub fn tray_state(&self) -> TrayState {
        TrayState {
            session: self.session,
            phase: self.phase,
            pending: self.pending,
            finish_queued: self.finish_queued,
            elapsed_secs: self.elapsed_secs,
        }
    }
}

struct State {
    coordinator: Coordinator,
    control: Option<Arc<dyn RecorderControl>>,
    finalize: Option<SessionId>,
    show: bool,
    last_mark: Option<(f64, Instant)>,
    tray_mode: TrayIconMode,
    tray_verified: bool,
    window_hidden: bool,
}

/// See the module documentation.
pub struct ControlHub {
    state: Mutex<State>,
    waker: Mutex<Option<Waker>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl ControlHub {
    pub fn new(tray_mode: TrayIconMode) -> Self {
        Self {
            state: Mutex::new(State {
                coordinator: Coordinator::new(),
                control: None,
                finalize: None,
                show: false,
                last_mark: None,
                tray_mode,
                tray_verified: false,
                window_hidden: false,
            }),
            waker: Mutex::new(None),
        }
    }

    /// How to wake the UI (set once the egui context exists).
    pub fn set_waker(&self, waker: Waker) {
        *lock(&self.waker) = Some(waker);
    }

    /// Wakes the UI from another thread (the browser bridge asking for an automatic
    /// start, which only the UI thread can open).
    pub fn wake_ui(&self, wake: Wake) {
        self.wake(wake);
    }

    fn wake(&self, wake: Wake) {
        if let Some(waker) = lock(&self.waker).as_ref() {
            waker(wake);
        }
    }

    /// A capture is opening its sources. `None` while another session is active.
    pub fn begin(&self, control: Arc<dyn RecorderControl>) -> Option<SessionId> {
        let mut state = lock(&self.state);
        let id = state.coordinator.begin()?;
        state.control = Some(control);
        state.finalize = None;
        state.last_mark = None;
        drop(state);
        self.wake(Wake::Repaint);
        Some(id)
    }

    /// Every source opened and the clock runs.
    pub fn started(&self, id: SessionId) {
        if lock(&self.state).coordinator.started(id) {
            self.wake(Wake::Repaint);
        }
    }

    /// The engine paused or resumed on its own (all sources lost).
    pub fn engine_reported(&self, id: SessionId, paused: bool) {
        lock(&self.state).coordinator.engine_reported(id, paused);
    }

    /// Runs a command from any thread. Serialized by the coordinator; engine calls run
    /// outside the lock.
    pub fn dispatch(&self, command: Command, origin: Origin) -> Outcome {
        match command {
            Command::Show => {
                lock(&self.state).show = true;
                self.wake(Wake::Raise);
                Outcome::Shown
            }
            Command::Control(id, action) => self.run(id, action, origin),
        }
    }

    fn run(&self, id: SessionId, action: Action, origin: Origin) -> Outcome {
        let (decision, control) = {
            let mut state = lock(&self.state);
            let decision = state.coordinator.request(id, action, Instant::now());
            (decision, state.control.clone())
        };
        let action = match decision {
            Decision::Execute(action) => action,
            Decision::Queued => {
                self.wake(Wake::Repaint);
                return Outcome::Queued;
            }
            Decision::Rejected(why) => return Outcome::Rejected(why),
        };
        let Some(control) = control else {
            let cause = tr!(
                es: "No hay ninguna grabación en curso.",
                en: "There's no recording in progress.",
            )
            .to_string();
            lock(&self.state)
                .coordinator
                .confirm(id, action, Err(cause.clone()));
            return Outcome::Failed(cause);
        };
        let mut outcome = Outcome::Done;
        let mut next = Some(action);
        let mut finalize = false;
        while let Some(action) = next {
            let result = match action {
                Action::Pause => control.pause().map(|()| None),
                Action::Resume => control.resume().map(|()| None),
                Action::Mark => control.mark().map(Some),
                Action::Finish => control.cut().map(|()| None),
            };
            let mut state = lock(&self.state);
            match &result {
                Ok(Some(secs)) => {
                    state.last_mark = Some((*secs, Instant::now()));
                    outcome = Outcome::Marked(*secs);
                }
                Ok(None) if action == Action::Finish => {
                    state.finalize = Some(id);
                    finalize = true;
                }
                Ok(None) => {}
                Err(cause) => outcome = Outcome::Failed(cause.clone()),
            }
            next = state.coordinator.confirm(id, action, result.map(|_| ()));
        }
        let wake = if finalize && origin != Origin::Window {
            Wake::Raise
        } else {
            Wake::Repaint
        };
        self.wake(wake);
        outcome
    }

    /// Finish was confirmed for this session: the UI closes the files now.
    pub fn take_finalize(&self) -> Option<SessionId> {
        lock(&self.state).finalize.take()
    }

    /// "Abrir Scrivano" was asked (tray or second launch).
    pub fn take_show(&self) -> bool {
        std::mem::take(&mut lock(&self.state).show)
    }

    /// The audio of `id` is saved.
    pub fn saved(&self, id: SessionId) {
        let mut state = lock(&self.state);
        state.coordinator.saved(id);
        if state.coordinator.session().is_none() {
            state.control = None;
        }
        drop(state);
        self.wake(Wake::Repaint);
    }

    /// Saving `id` failed; the tray keeps offering to open Scrivano to recover.
    pub fn save_failed(&self, id: SessionId, cause: String) {
        let mut state = lock(&self.state);
        state.coordinator.save_failed(id, cause);
        state.control = None;
        drop(state);
        self.wake(Wake::Repaint);
    }

    /// The window cancelled or discarded the session (never offered in the tray).
    pub fn abandon(&self, id: SessionId) {
        let mut state = lock(&self.state);
        state.coordinator.abandon(id);
        if state.coordinator.session().is_none() {
            state.control = None;
            state.finalize = None;
        }
    }

    pub fn acknowledge_failure(&self) {
        lock(&self.state).coordinator.acknowledge_failure();
    }

    pub fn set_tray_mode(&self, mode: TrayIconMode) {
        lock(&self.state).tray_mode = mode;
    }

    /// Whether a tray host shows our icon (checked over D-Bus by the tray thread).
    /// Returns the previous value; a change wakes the UI (it may have to show itself).
    pub fn set_tray_verified(&self, verified: bool) -> bool {
        let previous = std::mem::replace(&mut lock(&self.state).tray_verified, verified);
        if previous != verified {
            self.wake(Wake::Repaint);
        }
        previous
    }

    /// The window hid itself (the tray keeps its icon meanwhile) or showed again.
    pub fn set_window_hidden(&self, hidden: bool) {
        lock(&self.state).window_hidden = hidden;
    }

    pub fn snapshot(&self) -> HubSnapshot {
        let state = lock(&self.state);
        let c = &state.coordinator;
        let elapsed_secs = state
            .control
            .as_ref()
            .filter(|_| matches!(c.phase(), Phase::Recording | Phase::Paused | Phase::Saving))
            .map(|control| control.useful_secs())
            .unwrap_or(0.0);
        HubSnapshot {
            session: c.session(),
            phase: c.phase(),
            pending: c.pending(),
            finish_queued: c.finish_queued(),
            failure: c.failure().map(str::to_string),
            revision: c.revision(),
            elapsed_secs,
            last_mark: state.last_mark,
            tray_mode: state.tray_mode,
            tray_verified: state.tray_verified,
            window_hidden: state.window_hidden,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{OnceLock, Weak};

    /// Fake engine. `on_pause` runs inside the pause call (simulates a command that
    /// arrives from another thread while the engine is busy).
    #[derive(Default)]
    struct Fake {
        pauses: AtomicUsize,
        resumes: AtomicUsize,
        marks: AtomicUsize,
        cuts: AtomicUsize,
        fail_pause: bool,
        hub: OnceLock<Weak<ControlHub>>,
        reentrant: OnceLock<(SessionId, Action)>,
        reentrant_outcome: Mutex<Option<Outcome>>,
    }

    impl RecorderControl for Fake {
        fn pause(&self) -> Result<(), String> {
            self.pauses.fetch_add(1, Ordering::SeqCst);
            if let (Some(hub), Some((id, action))) =
                (self.hub.get().and_then(Weak::upgrade), self.reentrant.get())
            {
                let outcome = hub.dispatch(Command::Control(*id, *action), Origin::Tray);
                *lock(&self.reentrant_outcome) = Some(outcome);
            }
            if self.fail_pause {
                Err("sin reloj".into())
            } else {
                Ok(())
            }
        }
        fn resume(&self) -> Result<(), String> {
            self.resumes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn mark(&self) -> Result<f64, String> {
            self.marks.fetch_add(1, Ordering::SeqCst);
            Ok(12.5)
        }
        fn cut(&self) -> Result<(), String> {
            self.cuts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn useful_secs(&self) -> f64 {
            42.0
        }
    }

    fn live(fake: Fake) -> (Arc<ControlHub>, Arc<Fake>, SessionId) {
        let hub = Arc::new(ControlHub::new(TrayIconMode::WhileRecording));
        let fake = Arc::new(fake);
        let _ = fake.hub.set(Arc::downgrade(&hub));
        let id = hub.begin(fake.clone()).expect("idle hub");
        hub.started(id);
        (hub, fake, id)
    }

    fn ctl(id: SessionId, action: Action) -> Command {
        Command::Control(id, action)
    }

    #[test]
    fn window_and_tray_share_one_state() {
        let (hub, fake, id) = live(Fake::default());
        assert_eq!(
            hub.dispatch(ctl(id, Action::Pause), Origin::Window),
            Outcome::Done
        );
        assert_eq!(hub.snapshot().phase, Phase::Paused);
        // The tray's menu (built for "Grabando") is now stale: Pause again is refused.
        assert_eq!(
            hub.dispatch(ctl(id, Action::Pause), Origin::Tray),
            Outcome::Rejected(Rejection::NotAllowed)
        );
        assert_eq!(
            hub.dispatch(ctl(id, Action::Resume), Origin::Tray),
            Outcome::Done
        );
        assert_eq!(fake.pauses.load(Ordering::SeqCst), 1);
        assert_eq!(fake.resumes.load(Ordering::SeqCst), 1);
        assert_eq!(hub.snapshot().phase, Phase::Recording);
    }

    #[test]
    fn finish_arriving_during_a_pause_is_queued_then_run() {
        let fake = Fake::default();
        let (hub, fake, id) = live(fake);
        let _ = fake.reentrant.set((id, Action::Finish));
        assert_eq!(
            hub.dispatch(ctl(id, Action::Pause), Origin::Window),
            Outcome::Done
        );
        assert_eq!(*lock(&fake.reentrant_outcome), Some(Outcome::Queued));
        assert_eq!(fake.cuts.load(Ordering::SeqCst), 1, "queued finish ran");
        let snap = hub.snapshot();
        assert_eq!(snap.phase, Phase::Saving);
        assert_eq!(hub.take_finalize(), Some(id));
        assert_eq!(hub.take_finalize(), None, "taken once");
    }

    #[test]
    fn double_finish_cuts_once() {
        let (hub, fake, id) = live(Fake::default());
        hub.dispatch(ctl(id, Action::Finish), Origin::Tray);
        assert_eq!(
            hub.dispatch(ctl(id, Action::Finish), Origin::Window),
            Outcome::Rejected(Rejection::NotAllowed)
        );
        assert_eq!(fake.cuts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn markers_are_debounced_across_sources() {
        let (hub, fake, id) = live(Fake::default());
        assert_eq!(
            hub.dispatch(ctl(id, Action::Mark), Origin::Tray),
            Outcome::Marked(12.5)
        );
        assert_eq!(
            hub.dispatch(ctl(id, Action::Mark), Origin::Window),
            Outcome::Rejected(Rejection::Debounced)
        );
        assert_eq!(fake.marks.load(Ordering::SeqCst), 1);
        assert_eq!(hub.snapshot().last_mark.map(|m| m.0), Some(12.5));
    }

    #[test]
    fn engine_failure_is_reported_and_recoverable() {
        let (hub, _fake, id) = live(Fake {
            fail_pause: true,
            ..Fake::default()
        });
        assert_eq!(
            hub.dispatch(ctl(id, Action::Pause), Origin::Tray),
            Outcome::Failed("sin reloj".into())
        );
        let snap = hub.snapshot();
        assert_eq!(snap.phase, Phase::Recording);
        assert_eq!(snap.failure.as_deref(), Some("sin reloj"));
    }

    #[test]
    fn save_lifecycle() {
        let (hub, _fake, id) = live(Fake::default());
        hub.dispatch(ctl(id, Action::Finish), Origin::Window);
        assert_eq!(hub.snapshot().elapsed_secs, 42.0, "time shown while saving");
        hub.save_failed(id, "disco lleno".into());
        assert_eq!(hub.snapshot().phase, Phase::Failed);
        hub.acknowledge_failure();
        assert_eq!(hub.snapshot().phase, Phase::Idle);
        assert!(hub.begin(Arc::new(Fake::default())).is_some());
    }

    #[test]
    fn show_is_latched_and_wakes_with_raise() {
        let hub = ControlHub::new(TrayIconMode::Always);
        let wakes = Arc::new(Mutex::new(Vec::new()));
        let seen = wakes.clone();
        hub.set_waker(Box::new(move |w| lock(&seen).push(w)));
        assert_eq!(
            hub.dispatch(Command::Show, Origin::Instance),
            Outcome::Shown
        );
        assert!(hub.take_show());
        assert!(!hub.take_show());
        assert_eq!(*lock(&wakes), [Wake::Raise]);
    }

    #[test]
    fn finish_from_the_tray_raises_the_ui_to_close_the_files() {
        let (hub, _fake, id) = live(Fake::default());
        let wakes = Arc::new(Mutex::new(Vec::new()));
        let seen = wakes.clone();
        hub.set_waker(Box::new(move |w| lock(&seen).push(w)));
        hub.dispatch(ctl(id, Action::Pause), Origin::Tray);
        hub.dispatch(ctl(id, Action::Finish), Origin::Tray);
        assert_eq!(*lock(&wakes), [Wake::Repaint, Wake::Raise]);
    }

    #[test]
    fn abandoned_sessions_free_the_hub() {
        let (hub, _fake, id) = live(Fake::default());
        hub.abandon(id);
        assert_eq!(hub.snapshot().phase, Phase::Idle);
        assert_eq!(
            hub.dispatch(ctl(id, Action::Pause), Origin::Tray),
            Outcome::Rejected(Rejection::Obsolete)
        );
    }

    #[test]
    fn engine_shared_state_drives_a_real_clock() {
        let shared = Arc::new(EngineShared::new());
        let hub = ControlHub::new(TrayIconMode::WhileRecording);
        let id = hub.begin(shared.clone()).unwrap();
        assert_eq!(
            hub.dispatch(ctl(id, Action::Pause), Origin::Tray),
            Outcome::Rejected(Rejection::NotAllowed),
            "still opening"
        );
        hub.started(id);
        // The clock was never started here: the engine refuses and the phase stays.
        assert!(matches!(
            hub.dispatch(ctl(id, Action::Pause), Origin::Tray),
            Outcome::Failed(_)
        ));
        assert_eq!(hub.snapshot().phase, Phase::Recording);
    }

    #[test]
    fn tray_verification_is_remembered() {
        let hub = ControlHub::new(TrayIconMode::WhileRecording);
        assert!(!hub.set_tray_verified(true));
        assert!(hub.snapshot().tray_verified);
        hub.set_tray_mode(TrayIconMode::Always);
        assert_eq!(hub.snapshot().tray_mode, TrayIconMode::Always);
    }
}
