//! Reconnection schedule for a lost source (spec §4.7: "espera creciente limitada").

use std::time::Duration;

/// First wait after a source disappears.
pub const FIRST_RETRY: Duration = Duration::from_secs(1);
/// Longest wait between two attempts.
pub const MAX_RETRY: Duration = Duration::from_secs(30);

/// Wait before reconnection attempt number `attempt` (0-based): 1, 2, 4, 8, 16, 30, 30… s.
pub fn retry_delay(attempt: u32) -> Duration {
    let factor = 1u64.checked_shl(attempt.min(31)).unwrap_or(u64::MAX);
    let secs = FIRST_RETRY.as_secs().saturating_mul(factor);
    Duration::from_secs(secs).min(MAX_RETRY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_doubles_and_stays_bounded() {
        let secs: Vec<u64> = (0..8).map(|a| retry_delay(a).as_secs()).collect();
        assert_eq!(secs, vec![1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(retry_delay(u32::MAX), MAX_RETRY);
    }
}
