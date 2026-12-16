//! `scrivano-bridge`: the Chrome native messaging host of Scrivano.
//!
//! Chrome starts one host process per `connectNative()` and talks to it over stdin/stdout
//! with length-prefixed JSON frames. The host validates every message from the extension
//! and relays it, as one JSON line, to the running Scrivano app over the same-user Unix
//! socket `$XDG_RUNTIME_DIR/scrivano/bridge.sock`. Lines from the app go back as frames.
//!
//! When nothing listens (Scrivano closed, or its browser integration off) the host answers
//! `status{app_running:false, reason:"app_not_running"}` and keeps trying to connect, so
//! the extension sees the app appear without reconnecting. It never starts the app.

use std::io::{self, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use scrivano_bridge_protocol::framing::{
    read_frame, write_frame, write_line, FrameError, Line, LineReader, MAX_FROM_BROWSER,
};
use scrivano_bridge_protocol::{
    decode_app_message, decode_extension_message, encode_app_message, encode_extension_message,
    peer, AppMessage, ErrorCode, ExtensionMessage, ProtocolError, Status, MAX_LINE_BYTES,
};

/// How the relay behaves.
#[derive(Debug, Clone)]
pub struct Config {
    /// Socket of the app (`None`: no runtime dir, the app can never be reached).
    pub socket: Option<PathBuf>,
    /// Pause between connection attempts while the app is not reachable.
    pub retry: Duration,
}

impl Config {
    pub fn from_env() -> Self {
        Config {
            socket: scrivano_bridge_protocol::socket_path(),
            retry: Duration::from_secs(2),
        }
    }
}

/// Step used for read timeouts and sleeps, so the relay notices the end quickly.
const TICK: Duration = Duration::from_millis(200);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Writes one app message to the extension. Errors mean Chrome closed the port.
fn send<W: Write>(out: &Mutex<W>, message: &AppMessage) -> io::Result<()> {
    write_frame(&mut *lock(out), encode_app_message(message).as_bytes())
}

/// Connects to the app and checks that it runs as this user.
fn connect(socket: &std::path::Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(socket)?;
    peer::require_same_user(&stream)?;
    stream.set_read_timeout(Some(TICK))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    Ok(stream)
}

/// Runs the relay until the extension closes `input` (or Chrome stops reading `output`).
pub fn run<R, W>(mut input: R, output: W, config: Config) -> io::Result<()>
where
    R: Read,
    W: Write + Send + 'static,
{
    let out = Arc::new(Mutex::new(output));
    // Connect once before reading the extension, so a `hello` that arrives right away
    // reaches an app that is already running instead of getting `app_not_running`.
    let first = config
        .socket
        .as_deref()
        .and_then(|socket| connect(socket).ok());
    let app: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(first));
    let stop = Arc::new(AtomicBool::new(false));

    let reader = {
        let (out, app, stop) = (out.clone(), app.clone(), stop.clone());
        std::thread::Builder::new()
            .name("bridge-app".into())
            .spawn(move || app_loop(&config, &out, &app, &stop))?
    };

    let result = extension_loop(&mut input, &out, &app);
    stop.store(true, Ordering::SeqCst);
    if let Some(stream) = lock(&app).take() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    let _ = reader.join();
    result
}

/// stdin → app.
fn extension_loop<R: Read, W: Write>(
    input: &mut R,
    out: &Mutex<W>,
    app: &Mutex<Option<UnixStream>>,
) -> io::Result<()> {
    loop {
        let bytes = match read_frame(input, MAX_FROM_BROWSER) {
            Ok(bytes) => bytes,
            Err(FrameError::Eof) => return Ok(()),
            Err(FrameError::Truncated) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated frame",
                ))
            }
            Err(FrameError::TooLarge(n)) => {
                send(out, &ProtocolError::TooLarge(n).to_app_message())?;
                continue;
            }
            Err(FrameError::Io(e)) => return Err(e),
        };
        let message = match decode_extension_message(&bytes) {
            Ok(message) => message,
            Err(e) => {
                send(out, &e.to_app_message())?;
                continue;
            }
        };
        let line = encode_extension_message(&message);
        let delivered = {
            let mut guard = lock(app);
            match guard.as_mut() {
                Some(stream) => match write_line(stream, &line, MAX_LINE_BYTES) {
                    Ok(()) => true,
                    Err(_) => {
                        // The app went away; the reader notices and reconnects.
                        if let Some(stream) = guard.take() {
                            let _ = stream.shutdown(std::net::Shutdown::Both);
                        }
                        false
                    }
                },
                None => false,
            }
        };
        if !delivered
            && matches!(
                message,
                ExtensionMessage::Hello { .. } | ExtensionMessage::GetStatus {}
            )
        {
            send(out, &AppMessage::Status(Status::app_not_running()))?;
        }
    }
}

/// app → stdout, with reconnection.
fn app_loop<W: Write>(
    config: &Config,
    out: &Mutex<W>,
    app: &Mutex<Option<UnixStream>>,
    stop: &AtomicBool,
) {
    // `None` until the first attempt, so the first failure is reported once.
    let mut was_connected: Option<bool> = None;
    while !stop.load(Ordering::SeqCst) {
        // Reuse the connection `run` opened before the first message, if any.
        let existing = lock(app).take();
        let stream = match existing {
            Some(stream) => Some(Ok(stream)),
            None => config.socket.as_deref().map(connect),
        };
        let stream = match stream {
            Some(Ok(stream)) => stream,
            _ => {
                if was_connected != Some(false) {
                    was_connected = Some(false);
                    if send(out, &AppMessage::Status(Status::app_not_running())).is_err() {
                        return;
                    }
                }
                sleep_unless_stopped(config.retry, stop);
                continue;
            }
        };
        let reader = match stream.try_clone() {
            Ok(reader) => reader,
            Err(_) => {
                sleep_unless_stopped(config.retry, stop);
                continue;
            }
        };
        *lock(app) = Some(stream);
        let mut lines = LineReader::new(BufReader::new(reader), MAX_LINE_BYTES);
        loop {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            match lines.next_line() {
                Ok(Line::Text(bytes)) => {
                    let message = decode_app_message(&bytes).unwrap_or_else(|e| {
                        AppMessage::error(ErrorCode::Internal, format!("bad reply from app: {e}"))
                    });
                    if send(out, &message).is_err() {
                        return;
                    }
                }
                Ok(Line::Eof) => break,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    // Dropped by the writer after a failed send.
                    if lock(app).is_none() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        if let Some(stream) = lock(app).take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }
        was_connected = Some(false);
        if send(out, &AppMessage::Status(Status::app_not_running())).is_err() {
            return;
        }
    }
}

/// Inside the snap the host is declared with `refresh-mode: ignore-running`, so a
/// refresh does not wait for it: the host started from the old revision keeps running.
/// It is superseded once `/snap/<name>/current` points to another revision; it then
/// exits, and the extension reconnects to the new one. Outside the snap, or when either
/// revision is unknown, it is never superseded.
pub fn superseded(own_revision: Option<&str>, current_revision: Option<String>) -> bool {
    match (own_revision, current_revision) {
        (Some(own), Some(current)) => !own.is_empty() && own != current,
        _ => false,
    }
}

/// [`superseded`] for this process, from `$SNAP_REVISION` and `/snap/<name>/current`.
pub fn superseded_now() -> bool {
    let own = std::env::var("SNAP_REVISION").ok();
    let current = std::env::var("SNAP_INSTANCE_NAME")
        .ok()
        .and_then(|name| std::fs::read_link(format!("/snap/{name}/current")).ok())
        .map(|link| link.to_string_lossy().into_owned());
    superseded(own.as_deref(), current)
}

fn sleep_unless_stopped(total: Duration, stop: &AtomicBool) {
    let mut waited = Duration::ZERO;
    while waited < total && !stop.load(Ordering::SeqCst) {
        std::thread::sleep(TICK.min(total - waited));
        waited += TICK;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;
    use std::time::Instant;

    use scrivano_bridge_protocol::StatusReason;

    fn frame(json: &str) -> Vec<u8> {
        let mut out = Vec::new();
        write_frame(&mut out, json.as_bytes()).expect("frame");
        out
    }

    /// Reads frames from the host's stdout until `pred` matches one (or times out).
    fn wait_for(output: &mut UnixStream, pred: impl Fn(&AppMessage) -> bool) -> AppMessage {
        output
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let bytes = read_frame(output, 1 << 20).expect("frame from host");
            let message = decode_app_message(&bytes).expect("valid app message");
            if pred(&message) {
                return message;
            }
        }
        panic!("expected message never arrived");
    }

    fn start(socket: Option<PathBuf>) -> (UnixStream, UnixStream, std::thread::JoinHandle<()>) {
        let (stdin_test, stdin_host) = UnixStream::pair().expect("pair");
        let (stdout_host, stdout_test) = UnixStream::pair().expect("pair");
        let handle = std::thread::spawn(move || {
            let _ = run(
                stdin_host,
                stdout_host,
                Config {
                    socket,
                    retry: Duration::from_millis(100),
                },
            );
        });
        (stdin_test, stdout_test, handle)
    }

    fn not_running(m: &AppMessage) -> bool {
        matches!(m, AppMessage::Status(s) if s.reason == Some(StatusReason::AppNotRunning))
    }

    #[test]
    fn without_the_app_hello_gets_app_not_running() {
        let dir = tempfile::tempdir().expect("dir");
        let (mut stdin, mut stdout, handle) = start(Some(dir.path().join("none.sock")));
        stdin
            .write_all(&frame(
                r#"{"protocol_version":1,"type":"hello","extension_version":"0.1.0"}"#,
            ))
            .expect("write");
        let status = wait_for(&mut stdout, not_running);
        assert_eq!(status, AppMessage::Status(Status::app_not_running()));
        drop(stdin);
        handle.join().expect("relay ends when stdin closes");
    }

    #[test]
    fn invalid_and_oversized_messages_get_typed_errors() {
        let (mut stdin, mut stdout, handle) = start(None);
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"nope"}"#))
            .expect("write");
        let error = wait_for(&mut stdout, |m| matches!(m, AppMessage::Error { .. }));
        assert!(matches!(
            error,
            AppMessage::Error {
                code: ErrorCode::InvalidMessage,
                ..
            }
        ));
        stdin
            .write_all(&frame(&" ".repeat(MAX_FROM_BROWSER + 1)))
            .expect("write");
        let error = wait_for(&mut stdout, |m| matches!(m, AppMessage::Error { .. }));
        assert!(matches!(
            error,
            AppMessage::Error {
                code: ErrorCode::TooLarge,
                ..
            }
        ));
        stdin
            .write_all(&frame(r#"{"protocol_version":9,"type":"get_status"}"#))
            .expect("write");
        let error = wait_for(&mut stdout, |m| matches!(m, AppMessage::Error { .. }));
        assert!(matches!(
            error,
            AppMessage::Error {
                code: ErrorCode::UnsupportedVersion,
                ..
            }
        ));
        drop(stdin);
        handle.join().expect("ends");
    }

    #[test]
    fn relays_both_ways_and_drops_invalid_messages() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("bridge.sock");
        let listener = UnixListener::bind(&path).expect("bind");
        let app = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut writer = stream.try_clone().expect("clone");
            let running = AppMessage::Status(Status {
                app_running: true,
                recording: true,
                auto_record_enabled: false,
                reason: None,
                features: vec!["speakers_changed".into()],
                recording_since_ms: None,
            });
            write_line(&mut writer, &encode_app_message(&running), MAX_LINE_BYTES).expect("push");
            let mut received = Vec::new();
            for line in BufReader::new(stream).lines() {
                let line = line.expect("line");
                received.push(decode_extension_message(line.as_bytes()).expect("valid"));
                if received.len() == 7 {
                    break;
                }
            }
            received
        });
        let (mut stdin, mut stdout, handle) = start(Some(path));
        let pushed = wait_for(
            &mut stdout,
            |m| matches!(m, AppMessage::Status(s) if s.app_running),
        );
        assert!(matches!(
            &pushed,
            AppMessage::Status(Status {
                recording: true,
                ..
            })
        ));
        // The app's features reach the extension unchanged.
        assert!(matches!(&pushed, AppMessage::Status(s) if s.features == ["speakers_changed"]));
        // An invalid message between two valid ones never reaches the app.
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"get_status"}"#))
            .expect("write");
        stdin
            .write_all(&frame(
                r#"{"protocol_version":1,"type":"speaker_changed","meet_code":"bad","at":1}"#,
            ))
            .expect("write");
        // The additive messages are relayed like the others.
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"speakers_changed","meet_code":"abc-defg-hij","names":["Ana","Luis"],"at":4}"#))
            .expect("write");
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"self_identified","meet_code":"abc-defg-hij","name":"Gus"}"#))
            .expect("write");
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"consent_notice_sent","meet_code":"abc-defg-hij","sent_at":4,"participants":["Ana"," Luis "]}"#))
            .expect("write");
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"moment_marked","meet_code":"abc-defg-hij","at_ms":4,"kind":"decision"}"#))
            .expect("write");
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"moment_marked","meet_code":"abc-defg-hij","at_ms":4,"kind":"urgent"}"#))
            .expect("write");
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"presentation_changed","meet_code":"abc-defg-hij","at_ms":4,"presenting":true,"presenter":" Ana "}"#))
            .expect("write");
        stdin
            .write_all(&frame(r#"{"protocol_version":1,"type":"meeting_ended","meet_code":"abc-defg-hij","at":5}"#))
            .expect("write");
        let received = app.join().expect("app thread");
        assert_eq!(
            received,
            vec![
                ExtensionMessage::GetStatus {},
                ExtensionMessage::SpeakersChanged {
                    meet_code: "abc-defg-hij".into(),
                    names: vec!["Ana".into(), "Luis".into()],
                    at: 4
                },
                ExtensionMessage::SelfIdentified {
                    meet_code: "abc-defg-hij".into(),
                    name: "Gus".into()
                },
                ExtensionMessage::ConsentNoticeSent {
                    meet_code: "abc-defg-hij".into(),
                    sent_at: 4,
                    participants: vec!["Ana".into(), "Luis".into()]
                },
                ExtensionMessage::MomentMarked {
                    meet_code: "abc-defg-hij".into(),
                    at_ms: 4,
                    kind: scrivano_bridge_protocol::MomentKind::Decision,
                },
                ExtensionMessage::PresentationChanged {
                    meet_code: "abc-defg-hij".into(),
                    at_ms: 4,
                    presenting: true,
                    presenter: Some("Ana".into()),
                },
                ExtensionMessage::MeetingEnded {
                    meet_code: "abc-defg-hij".into(),
                    at: 5
                }
            ]
        );
        // The app went away: the host says so.
        wait_for(&mut stdout, not_running);
        drop(stdin);
        handle.join().expect("ends");
    }

    #[test]
    fn hello_reaches_an_app_that_is_already_running() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("bridge.sock");
        let listener = UnixListener::bind(&path).expect("bind");
        // This app pushes nothing on connect: it only answers `hello`.
        let app = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut writer = stream.try_clone().expect("clone");
            let mut lines = BufReader::new(stream).lines();
            let line = lines.next().expect("hello").expect("line");
            assert!(matches!(
                decode_extension_message(line.as_bytes()).expect("valid"),
                ExtensionMessage::Hello { .. }
            ));
            let running = AppMessage::Status(Status {
                app_running: true,
                recording: false,
                auto_record_enabled: false,
                reason: None,
                features: Vec::new(),
                recording_since_ms: None,
            });
            write_line(&mut writer, &encode_app_message(&running), MAX_LINE_BYTES).expect("reply");
            // Keep the connection open until the host is done.
            let _ = lines.next();
        });
        let (mut stdin, mut stdout, handle) = start(Some(path));
        stdin
            .write_all(&frame(
                r#"{"protocol_version":1,"type":"hello","extension_version":"0.1.0"}"#,
            ))
            .expect("write");
        let first = wait_for(&mut stdout, |_| true);
        assert!(
            matches!(&first, AppMessage::Status(s) if s.app_running),
            "first reply was {first:?}"
        );
        drop(stdin);
        handle.join().expect("ends");
        app.join().expect("app thread");
    }

    #[test]
    fn a_bridge_is_superseded_only_when_a_newer_revision_is_current() {
        assert!(superseded(Some("20"), Some("21".into())));
        assert!(!superseded(Some("21"), Some("21".into())));
        // Outside the snap, or when the link cannot be read: keep running.
        assert!(!superseded(None, Some("21".into())));
        assert!(!superseded(Some("21"), None));
        assert!(!superseded(Some(""), Some("21".into())));
    }

    #[test]
    fn truncated_input_ends_the_relay() {
        let (mut stdin, _stdout, handle) = start(None);
        stdin.write_all(&[5, 0]).expect("write");
        drop(stdin);
        handle.join().expect("ends");
    }
}
