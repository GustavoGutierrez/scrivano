//! What closing the window means while recording (pure, unit-tested; applied by
//! `ui/window.rs`).
//!
//! - Closing never stops a recording. The window goes to the background: hidden when a
//!   tray icon is *verified* visible (the tray is then the way back), minimized
//!   otherwise (the taskbar keeps access). Creating an icon does not prove anyone can
//!   see it, hence the verification.
//! - Quitting while recording is explicit: "Finalizar y salir" (the audio is saved
//!   first) or "Cancelar". The tray never discards.
//! - If the tray disappears while the window is hidden, the window shows again.

use crate::coordinator::Phase;

/// Reaction to the window manager's close request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseRequest {
    /// Nothing is recording: close.
    Close,
    /// A recording is open: ask (keep recording in the background, finish and quit,
    /// or cancel).
    Ask,
    /// The audio is being saved: close as soon as it is.
    WaitForSave,
}

pub fn on_close_request(capture_open: bool, phase: Phase) -> CloseRequest {
    if capture_open || matches!(phase, Phase::Starting | Phase::Recording | Phase::Paused) {
        CloseRequest::Ask
    } else if phase == Phase::Saving {
        CloseRequest::WaitForSave
    } else {
        CloseRequest::Close
    }
}

/// Where the window goes when it keeps recording in the background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    /// Hidden: only while the tray icon is verified visible.
    Hide,
    /// Minimized: always reachable from the taskbar.
    Minimize,
}

pub fn background(tray_verified: bool) -> Background {
    if tray_verified {
        Background::Hide
    } else {
        Background::Minimize
    }
}

/// A hidden window must come back when the tray can no longer show its icon.
pub fn must_reveal(window_hidden: bool, tray_verified: bool) -> bool {
    window_hidden && !tray_verified
}

/// Progress of "Finalizar y salir".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitStep {
    Wait,
    /// The audio is saved: close now.
    Exit,
    /// Saving failed: stay open so the recording can be recovered.
    Abort,
}

pub fn exit_step(capture_open: bool, phase: Phase) -> ExitStep {
    match phase {
        _ if capture_open => ExitStep::Wait,
        Phase::Idle => ExitStep::Exit,
        Phase::Failed => ExitStep::Abort,
        _ => ExitStep::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_never_stops_a_recording() {
        for phase in [Phase::Starting, Phase::Recording, Phase::Paused] {
            assert_eq!(
                on_close_request(false, phase),
                CloseRequest::Ask,
                "{phase:?}"
            );
        }
        assert_eq!(on_close_request(true, Phase::Idle), CloseRequest::Ask);
        assert_eq!(
            on_close_request(false, Phase::Saving),
            CloseRequest::WaitForSave
        );
        assert_eq!(on_close_request(false, Phase::Idle), CloseRequest::Close);
        assert_eq!(on_close_request(false, Phase::Failed), CloseRequest::Close);
    }

    #[test]
    fn hide_only_with_a_verified_tray() {
        assert_eq!(background(true), Background::Hide);
        assert_eq!(background(false), Background::Minimize);
    }

    #[test]
    fn hidden_window_returns_when_the_tray_is_lost() {
        assert!(must_reveal(true, false));
        assert!(!must_reveal(true, true));
        assert!(!must_reveal(false, false));
    }

    #[test]
    fn finish_and_quit_waits_for_the_audio() {
        assert_eq!(exit_step(true, Phase::Recording), ExitStep::Wait);
        assert_eq!(
            exit_step(true, Phase::Idle),
            ExitStep::Wait,
            "not taken yet"
        );
        assert_eq!(exit_step(false, Phase::Saving), ExitStep::Wait);
        assert_eq!(exit_step(false, Phase::Idle), ExitStep::Exit);
        assert_eq!(exit_step(false, Phase::Failed), ExitStep::Abort);
    }
}
