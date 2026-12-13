//! Shared audio vocabulary. Capture itself lives in [`crate::capture`] (two tracks,
//! 48 kHz, PulseAudio/PipeWire); this module keeps the plain failure kinds the
//! environment checks explain to the user.

/// Why a capture could not run (shown to the user in plain words, see
/// [`crate::health::capture_failure_message`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureFailure {
    /// The sound service did not answer (often a missing permission inside the snap).
    ServerUnavailable,
    /// The chosen microphone or output could not be opened.
    SourceUnavailable,
    /// The capture stopped in the middle of a recording.
    Interrupted,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_distinct() {
        assert_ne!(
            CaptureFailure::ServerUnavailable,
            CaptureFailure::SourceUnavailable
        );
        assert_ne!(
            CaptureFailure::SourceUnavailable,
            CaptureFailure::Interrupted
        );
    }
}
