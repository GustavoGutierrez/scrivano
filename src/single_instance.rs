//! Single instance: a second launch brings the running window to the front instead of
//! opening another Scrivano (two instances would fight over devices, the database and
//! the recording).
//!
//! The first process takes an exclusive lock on `instance.lock` and listens on
//! `instance.sock`, both in `$XDG_RUNTIME_DIR/scrivano` (per snap inside the snap). A
//! later process fails to take the lock, sends `show` through the socket and exits.
//! The lock (not the socket) decides who is first, so a stale socket left by a crash
//! never blocks a launch: the new owner removes it and binds again.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LOCK_FILE: &str = "instance.lock";
const SOCKET_FILE: &str = "instance.sock";
/// Longest request line accepted.
const MAX_LINE: usize = 64;
/// How long a second launch keeps trying while the first one is still starting.
const CONNECT_ATTEMPTS: u32 = 15;
const CONNECT_DELAY: Duration = Duration::from_millis(200);
const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// What a second launch can ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Restore, unminimize and focus the window.
    Show,
}

/// Bytes sent for a request.
pub fn encode(request: Request) -> &'static [u8] {
    match request {
        Request::Show => b"show\n",
    }
}

/// Parses one request line (trailing whitespace ignored). Unknown requests: `None`.
pub fn parse_request(line: &str) -> Option<Request> {
    match line.trim_end() {
        "show" => Some(Request::Show),
        _ => None,
    }
}

const REPLY_OK: &[u8] = b"ok\n";

/// Directory of the lock and the socket. `SCRIVANO_INSTANCE_DIR` overrides it (tests and
/// sandboxes); otherwise `$XDG_RUNTIME_DIR/scrivano`, falling back to the config dir.
pub fn default_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("SCRIVANO_INSTANCE_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    dirs::runtime_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("scrivano")
}

/// Result of [`acquire`].
pub enum Role {
    /// This is the only Scrivano: keep the guard alive and [`Primary::serve`] requests.
    Primary(Primary),
    /// Another Scrivano runs and was asked to show itself.
    Delivered,
    /// Another Scrivano holds the lock but did not answer.
    Unreachable(io::Error),
}

/// Lock guard and listening socket of the first instance.
pub struct Primary {
    _lock: File,
    listener: UnixListener,
    socket: PathBuf,
}

impl Primary {
    pub fn socket_path(&self) -> &Path {
        &self.socket
    }

    /// Answers requests on a background thread for the rest of the process. The lock
    /// guard moves into the thread, so it lives as long as the process.
    pub fn serve(self, on_request: impl Fn(Request) + Send + 'static) -> io::Result<()> {
        std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || {
                let _lock = self._lock;
                for stream in self.listener.incoming() {
                    match stream {
                        Ok(stream) => {
                            if let Some(request) = answer(stream) {
                                on_request(request);
                            }
                        }
                        Err(e) => eprintln!("[instance] conexión rechazada: {e}"),
                    }
                }
            })
            .map(|_| ())
    }
}

/// Reads one request and replies. Malformed or slow clients are dropped.
fn answer(stream: UnixStream) -> Option<Request> {
    stream.set_read_timeout(Some(IO_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(IO_TIMEOUT)).ok()?;
    let mut line = String::new();
    let mut reader = BufReader::new(stream.try_clone().ok()?).take(MAX_LINE as u64);
    reader.read_line(&mut line).ok()?;
    let request = parse_request(&line)?;
    let mut stream = stream;
    let _ = stream.write_all(REPLY_OK);
    Some(request)
}

/// Sends `request` to the running instance and waits for its reply.
fn deliver(socket: &Path, request: Request) -> io::Result<()> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.write_all(encode(request))?;
    let mut reply = String::new();
    BufReader::new(stream)
        .take(MAX_LINE as u64)
        .read_line(&mut reply)?;
    if reply.as_bytes() == REPLY_OK {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("respuesta inesperada: {reply:?}"),
        ))
    }
}

/// Becomes the primary instance in `dir`, or asks the running one to show itself.
pub fn acquire(dir: &Path) -> io::Result<Role> {
    std::fs::create_dir_all(dir)?;
    restrict_to_owner(dir);
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))?;
    let socket = dir.join(SOCKET_FILE);
    match lock.try_lock() {
        Ok(()) => {
            // We own the lock: any socket file is a leftover of a crashed instance.
            match std::fs::remove_file(&socket) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            let listener = UnixListener::bind(&socket)?;
            Ok(Role::Primary(Primary {
                _lock: lock,
                listener,
                socket,
            }))
        }
        Err(TryLockError::WouldBlock) => {
            // i18n-ignore (log only)
            let mut last = io::Error::new(io::ErrorKind::NotFound, "sin socket");
            for _ in 0..CONNECT_ATTEMPTS {
                match deliver(&socket, Request::Show) {
                    Ok(()) => return Ok(Role::Delivered),
                    Err(e) => last = e,
                }
                std::thread::sleep(CONNECT_DELAY);
            }
            Ok(Role::Unreachable(last))
        }
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// The runtime dir is private already; a fallback dir is made private too.
fn restrict_to_owner(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn requests_round_trip() {
        let text = std::str::from_utf8(encode(Request::Show)).unwrap();
        assert_eq!(parse_request(text), Some(Request::Show));
        assert_eq!(parse_request("show\r\n"), Some(Request::Show));
    }

    #[test]
    fn unknown_requests_are_ignored() {
        for bad in ["", "\n", "SHOW", "show please", "quit", " show"] {
            assert_eq!(parse_request(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn second_launch_shows_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let Role::Primary(primary) = acquire(dir.path()).unwrap() else {
            panic!("first launch must be primary");
        };
        let (tx, rx) = mpsc::channel();
        primary
            .serve(move |r| {
                let _ = tx.send(r);
            })
            .unwrap();
        assert!(matches!(acquire(dir.path()).unwrap(), Role::Delivered));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Request::Show
        );
    }

    #[test]
    fn stale_socket_does_not_block_a_new_primary() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SOCKET_FILE), b"left by a crash").unwrap();
        assert!(matches!(acquire(dir.path()).unwrap(), Role::Primary(_)));
    }

    #[test]
    fn lock_is_released_with_the_primary() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire(dir.path()).unwrap();
        assert!(matches!(first, Role::Primary(_)));
        drop(first);
        assert!(matches!(acquire(dir.path()).unwrap(), Role::Primary(_)));
    }

    #[test]
    fn garbage_on_the_socket_is_not_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let Role::Primary(primary) = acquire(dir.path()).unwrap() else {
            panic!("primary");
        };
        let socket = primary.socket_path().to_path_buf();
        let (tx, rx) = mpsc::channel();
        primary
            .serve(move |r| {
                let _ = tx.send(r);
            })
            .unwrap();
        let mut stream = UnixStream::connect(&socket).unwrap();
        stream.write_all(&[b'x'; 200]).unwrap();
        drop(stream);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        // Still serving after the bad client.
        deliver(&socket, Request::Show).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            Request::Show
        );
    }
}
