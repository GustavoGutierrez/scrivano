//! Small helpers to run external programs without ever blocking for long.
//!
//! Every probe (pactl, snapctl, df) and every "open this page" launcher goes through
//! here, so a stuck program can never freeze a caller: the child is killed when the
//! timeout expires.

use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How often a running child is polled.
const POLL_INTERVAL: Duration = Duration::from_millis(15);

/// Output of a program that finished before its timeout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedOutput {
    /// Exit code (`None` when the program was killed by a signal).
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl TimedOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Why a program could not report a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// The program does not exist or could not be started.
    Spawn(String),
    /// The program was still running at the timeout and was killed.
    TimedOut,
}

/// Runs `program args` and waits at most `timeout` for it to finish.
///
/// stdout and stderr are read on helper threads, so a chatty program can never
/// dead-lock on a full pipe. The program runs with the C locale, so its output can be
/// parsed the same way whatever the desktop language is (`pactl` translates its keys).
pub fn run_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<TimedOutput, RunError> {
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| RunError::Spawn(e.to_string()))?;

    let stdout = child.stdout.take().map(spawn_reader);
    let stderr = child.stderr.take().map(spawn_reader);

    let status = match wait_with_deadline(&mut child, timeout) {
        Some(status) => status,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(RunError::TimedOut);
        }
    };

    let collect = |handle: Option<thread::JoinHandle<String>>| {
        handle.and_then(|h| h.join().ok()).unwrap_or_default()
    };
    Ok(TimedOutput {
        code: status.code(),
        stdout: collect(stdout),
        stderr: collect(stderr),
    })
}

/// Result of starting a program that may keep running (a settings window, a store).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// The program does not exist or could not be started.
    SpawnFailed,
    /// It finished with exit code 0 (for example, it handed over to a running instance).
    ExitedOk,
    /// It finished with an error.
    ExitedWithError,
    /// It was still running after the grace period: it opened its own window.
    StillRunning,
}

impl LaunchOutcome {
    /// `true` when the launch most likely showed something to the user.
    pub fn opened(self) -> bool {
        matches!(self, LaunchOutcome::ExitedOk | LaunchOutcome::StillRunning)
    }
}

/// Starts `program args` detached from our stdio and classifies what happened within
/// `grace`. A program still running after `grace` is left running and reaped on a
/// background thread (no zombie processes).
pub fn launch_detached(program: &str, args: &[&str], grace: Duration) -> LaunchOutcome {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return LaunchOutcome::SpawnFailed,
    };
    match wait_with_deadline(&mut child, grace) {
        Some(status) if status.success() => LaunchOutcome::ExitedOk,
        Some(_) => LaunchOutcome::ExitedWithError,
        None => {
            thread::spawn(move || {
                let _ = child.wait();
            });
            LaunchOutcome::StillRunning
        }
    }
}

fn spawn_reader<R: Read + Send + 'static>(mut source: R) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = source.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Polls `child` until it exits or `timeout` passes (`None`).
fn wait_with_deadline(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_with_timeout_returns_output_of_fast_programs() {
        let out = run_with_timeout("sh", &["-c", "echo hola; echo fallo >&2; exit 3"], {
            Duration::from_secs(5)
        })
        .expect("sh runs");
        assert_eq!(out.code, Some(3));
        assert!(!out.success());
        assert_eq!(out.stdout.trim(), "hola");
        assert_eq!(out.stderr.trim(), "fallo");
    }

    #[test]
    fn run_with_timeout_uses_the_c_locale() {
        let out = run_with_timeout("sh", &["-c", "echo $LC_ALL"], Duration::from_secs(5))
            .expect("sh runs");
        assert_eq!(out.stdout.trim(), "C");
    }

    #[test]
    fn run_with_timeout_kills_programs_that_hang() {
        let started = Instant::now();
        let result = run_with_timeout("sleep", &["5"], Duration::from_millis(200));
        assert_eq!(result, Err(RunError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn run_with_timeout_reports_missing_programs() {
        let result = run_with_timeout("scrivano-no-such-program", &[], Duration::from_secs(1));
        assert!(matches!(result, Err(RunError::Spawn(_))));
    }

    #[test]
    fn run_with_timeout_reads_large_outputs_without_deadlock() {
        // More than a pipe buffer (64 KiB) of output.
        let out = run_with_timeout("sh", &["-c", "head -c 300000 /dev/zero | tr '\\0' a"], {
            Duration::from_secs(5)
        })
        .expect("sh runs");
        assert_eq!(out.stdout.len(), 300_000);
    }

    #[test]
    fn launch_outcomes_are_classified() {
        let grace = Duration::from_millis(300);
        assert_eq!(launch_detached("true", &[], grace), LaunchOutcome::ExitedOk);
        assert_eq!(
            launch_detached("false", &[], grace),
            LaunchOutcome::ExitedWithError
        );
        assert_eq!(
            launch_detached("scrivano-no-such-program", &[], grace),
            LaunchOutcome::SpawnFailed
        );
        assert_eq!(
            launch_detached("sleep", &["2"], grace),
            LaunchOutcome::StillRunning
        );
    }

    #[test]
    fn only_successful_launches_count_as_opened() {
        assert!(LaunchOutcome::ExitedOk.opened());
        assert!(LaunchOutcome::StillRunning.opened());
        assert!(!LaunchOutcome::ExitedWithError.opened());
        assert!(!LaunchOutcome::SpawnFailed.opened());
    }
}
