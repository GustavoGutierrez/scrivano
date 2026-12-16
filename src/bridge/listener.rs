//! Unix socket server of the bridge: accepts same-user connections from
//! `scrivano-bridge`, feeds validated messages to [`BridgeShared`], answers with
//! `status`, and pushes a fresh `status` when the recording state changes.

use std::io::{self, BufReader};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use scrivano_bridge_protocol::framing::{write_line, Line, LineReader};
use scrivano_bridge_protocol::ratelimit::TokenBucket;
use scrivano_bridge_protocol::{
    decode_extension_message, encode_app_message, peer, AppMessage, ErrorCode, ExtensionMessage,
    MAX_LINE_BYTES,
};

use super::BridgeShared;

/// Concurrent connections (one per open extension port; Chrome normally has one).
pub const MAX_CONNECTIONS: usize = 8;
const ACCEPT_POLL: Duration = Duration::from_millis(200);
const READ_TICK: Duration = Duration::from_secs(1);

/// A running listener. Dropping it stops it and removes the socket.
pub struct Listener {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    path: PathBuf,
}

impl Listener {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Creates the socket folder with mode 0700 and refuses one owned by another user.
fn prepare_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != peer::current_uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a folder owned by this user", dir.display()),
        ));
    }
    if meta.permissions().mode() & 0o777 != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Binds `path` (removing a stale socket nobody answers on).
fn bind(path: &Path) -> io::Result<UnixListener> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no folder"))?;
    prepare_dir(dir)?;
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "another Scrivano is already listening",
            ));
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Starts listening on `path`. Errors are returned (never panics); the caller only logs
/// them and shows them in Ajustes and "Estado y ayuda".
pub fn start(path: &Path, shared: Arc<BridgeShared>) -> io::Result<Listener> {
    let listener = bind(path)?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let stop = stop.clone();
        std::thread::Builder::new()
            .name("bridge-listener".into())
            .spawn(move || accept_loop(listener, shared, stop))?
    };
    Ok(Listener {
        stop,
        thread: Some(thread),
        path: path.to_path_buf(),
    })
}

fn accept_loop(listener: UnixListener, shared: Arc<BridgeShared>, stop: Arc<AtomicBool>) {
    let active = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Err(e) = peer::require_same_user(&stream) {
                    eprintln!("[bridge] conexión rechazada: {e}");
                    continue;
                }
                if active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                    eprintln!("[bridge] demasiadas conexiones: se rechaza una");
                    continue;
                }
                active.fetch_add(1, Ordering::SeqCst);
                let (shared, stop, counter) = (shared.clone(), stop.clone(), active.clone());
                let spawned = std::thread::Builder::new()
                    .name("bridge-conn".into())
                    .spawn(move || {
                        if let Err(e) = serve(stream, &shared, &stop) {
                            eprintln!("[bridge] conexión cerrada: {e}");
                        }
                        counter.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    active.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(ACCEPT_POLL),
            Err(e) => {
                eprintln!("[bridge] error al aceptar: {e}");
                std::thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

fn reply(stream: &mut UnixStream, message: &AppMessage) -> io::Result<()> {
    write_line(stream, &encode_app_message(message), MAX_LINE_BYTES)
}

/// One connection from `scrivano-bridge`.
fn serve(stream: UnixStream, shared: &BridgeShared, stop: &AtomicBool) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(READ_TICK))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut writer = stream.try_clone()?;
    let mut lines = LineReader::new(BufReader::new(stream), MAX_LINE_BYTES);
    let mut speakers = TokenBucket::speaker_events();
    let mut participants = TokenBucket::participant_updates();
    // Marks and presentation changes: their own budget, so a burst of participant
    // updates never drops a mark.
    let mut meet_events = TokenBucket::participant_updates();
    let mut last_status = shared.status();
    reply(&mut writer, &AppMessage::Status(last_status.clone()))?;
    while !stop.load(Ordering::SeqCst) {
        match lines.next_line() {
            Ok(Line::Text(bytes)) => {
                let message = match decode_extension_message(&bytes) {
                    Ok(message) => message,
                    Err(e) => {
                        reply(&mut writer, &e.to_app_message())?;
                        continue;
                    }
                };
                let allowed = match &message {
                    ExtensionMessage::SpeakerChanged { .. }
                    | ExtensionMessage::SpeakersChanged { .. } => speakers.try_take(Instant::now()),
                    ExtensionMessage::Participants { .. }
                    | ExtensionMessage::SelfIdentified { .. }
                    | ExtensionMessage::ConsentNoticeSent { .. } => {
                        participants.try_take(Instant::now())
                    }
                    ExtensionMessage::MomentMarked { .. }
                    | ExtensionMessage::PresentationChanged { .. } => {
                        meet_events.try_take(Instant::now())
                    }
                    _ => true,
                };
                if !allowed {
                    reply(
                        &mut writer,
                        &AppMessage::error(ErrorCode::RateLimited, "too many events"),
                    )?;
                    continue;
                }
                let answers = matches!(
                    message,
                    ExtensionMessage::Hello { .. } | ExtensionMessage::GetStatus {}
                );
                shared.receive(message);
                let status = shared.status();
                if answers || status != last_status {
                    reply(&mut writer, &AppMessage::Status(status.clone()))?;
                    last_status = status;
                }
            }
            Ok(Line::Eof) => return Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                let status = shared.status();
                if status != last_status {
                    reply(&mut writer, &AppMessage::Status(status.clone()))?;
                    last_status = status;
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::core::{BridgeSettings, ClockReading};
    use crate::bridge::AppPort;
    use crate::coordinator::SessionId;
    use scrivano_bridge_protocol::{decode_app_message, encode_extension_message, Status};
    use std::io::Write;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeApp {
        clock: Mutex<ClockReading>,
        finished: Mutex<Vec<SessionId>>,
        wakes: AtomicUsize,
    }

    impl AppPort for FakeApp {
        fn clock(&self) -> ClockReading {
            *self.clock.lock().expect("clock")
        }
        fn finish(&self, session: SessionId) {
            self.finished.lock().expect("finished").push(session);
        }
        fn wake_for_auto_start(&self) {
            self.wakes.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn shared(app: Arc<FakeApp>, db: Option<PathBuf>) -> Arc<BridgeShared> {
        Arc::new(BridgeShared::new(
            BridgeSettings {
                enabled: true,
                auto_record: true,
                terms_accepted: true,
            },
            app,
            db,
        ))
    }

    fn read_status(lines: &mut LineReader<BufReader<UnixStream>>) -> AppMessage {
        loop {
            match lines.next_line() {
                Ok(Line::Text(bytes)) => return decode_app_message(&bytes).expect("valid"),
                Ok(Line::Eof) => panic!("closed"),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }

    fn connect(path: &Path) -> (UnixStream, LineReader<BufReader<UnixStream>>) {
        let stream = UnixStream::connect(path).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        let reader = LineReader::new(BufReader::new(stream.try_clone().expect("clone")), 1 << 16);
        (stream, reader)
    }

    fn send(stream: &mut UnixStream, message: &ExtensionMessage) {
        write_line(stream, &encode_extension_message(message), MAX_LINE_BYTES).expect("send");
    }

    #[test]
    fn round_trip_auto_start_and_status_push() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("scrivano").join("bridge.sock");
        let app = Arc::new(FakeApp::default());
        let shared = shared(app.clone(), None);
        let listener = start(&path, shared.clone()).expect("listen");
        let mode = std::fs::metadata(path.parent().expect("dir"))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        let (mut stream, mut lines) = connect(&path);
        assert!(
            matches!(read_status(&mut lines), AppMessage::Status(s) if s.app_running && !s.recording)
        );
        send(
            &mut stream,
            &ExtensionMessage::Hello {
                extension_version: "0.1.0".into(),
            },
        );
        assert!(matches!(read_status(&mut lines), AppMessage::Status(s) if s.auto_record_enabled));
        send(
            &mut stream,
            &ExtensionMessage::MeetingStarted {
                meet_code: "abc-defg-hij".into(),
                title: Some("Sync".into()),
                url: "https://meet.google.com/abc-defg-hij".into(),
                started_at: 1,
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.wakes.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(app.wakes.load(Ordering::SeqCst), 1);
        assert!(shared.take_auto_start().is_some());
        assert!(shared.extension_seen().is_some());
        // Recording state changes are pushed without a request.
        *app.clock.lock().expect("clock") = ClockReading {
            useful_secs: 1.0,
            running: true,
            recording: true,
        };
        assert!(matches!(
            read_status(&mut lines),
            AppMessage::Status(Status {
                recording: true,
                ..
            })
        ));
        // Garbage gets an error, the connection survives.
        stream.write_all(b"{not json}\n").expect("write");
        assert!(matches!(
            read_status(&mut lines),
            AppMessage::Error {
                code: ErrorCode::InvalidMessage,
                ..
            }
        ));
        drop(listener);
        assert!(!path.exists(), "socket removed on stop");
    }

    #[test]
    fn speaker_floods_are_rate_limited() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("bridge.sock");
        let shared = shared(Arc::new(FakeApp::default()), None);
        let _listener = start(&path, shared).expect("listen");
        let (mut stream, mut lines) = connect(&path);
        read_status(&mut lines);
        for _ in 0..40 {
            send(
                &mut stream,
                &ExtensionMessage::SpeakerChanged {
                    meet_code: "abc-defg-hij".into(),
                    name: Some("Ana".into()),
                    at: 1,
                },
            );
        }
        assert!(matches!(
            read_status(&mut lines),
            AppMessage::Error {
                code: ErrorCode::RateLimited,
                ..
            }
        ));
    }

    #[test]
    fn bind_failure_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().expect("dir");
        // The socket folder is a regular file: it can never be created.
        let blocker = dir.path().join("scrivano");
        std::fs::write(&blocker, b"x").expect("file");
        let shared = shared(Arc::new(FakeApp::default()), None);
        assert!(start(&blocker.join("bridge.sock"), shared).is_err());
    }

    #[test]
    fn stale_socket_is_replaced_but_a_live_one_is_not() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("bridge.sock");
        drop(UnixListener::bind(&path).expect("stale"));
        assert!(path.exists());
        let first =
            start(&path, shared(Arc::new(FakeApp::default()), None)).expect("replaces stale");
        let second = start(&path, shared(Arc::new(FakeApp::default()), None));
        assert_eq!(
            second.err().map(|e| e.kind()),
            Some(io::ErrorKind::AddrInUse)
        );
        first.stop();
    }
}
