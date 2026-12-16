//! Messages between the Scrivano browser extension, its native messaging host
//! (`scrivano-bridge`) and the running Scrivano app.
//!
//! ```text
//! extension ──(Chrome stdio frames)──▶ scrivano-bridge ──(JSON lines, Unix socket)──▶ app
//! ```
//!
//! Every message is one JSON object with `protocol_version` and a `type` tag. Everything
//! that crosses a process boundary is parsed with [`decode_extension_message`] or
//! [`decode_app_message`], which bound every string and list and never panic.
//!
//! Only `serde` (plus `libc` on Unix for [`peer`]) lives here, so the app, the host and
//! the tests share one definition.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod framing;
#[cfg(unix)]
pub mod peer;
pub mod ratelimit;

/// Bumped on every incompatible change of the messages.
pub const PROTOCOL_VERSION: u32 = 1;

/// Name of the native messaging host (the manifest file is `<HOST_NAME>.json`).
pub const HOST_NAME: &str = "com.scrivano.bridge";

/// Fixed ID of the extension, derived from the public `key` in its `manifest.json`
/// (SHA-256 of the DER public key, first 32 hex digits mapped `0-f` → `a-p`).
pub const EXTENSION_ID: &str = "fengdkpabpjfamabjklednejcjoabhaa";

/// Executable name of the host (without the platform suffix).
pub const BRIDGE_BINARY: &str = "scrivano-bridge";

/// Environment variable that overrides the socket path (tests and sandboxes).
pub const SOCKET_ENV: &str = "SCRIVANO_BRIDGE_SOCKET";

/// Socket file name inside `$XDG_RUNTIME_DIR/scrivano`.
pub const SOCKET_FILE: &str = "bridge.sock";

// ── Limits ───────────────────────────────────────────────────────────────────

pub const MAX_EXTENSION_VERSION_CHARS: usize = 32;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_URL_CHARS: usize = 512;
pub const MAX_NAME_CHARS: usize = 100;
pub const MAX_PARTICIPANTS: usize = 250;
/// Most names in one `speakers_changed` set (people speaking at the same time).
pub const MAX_ACTIVE_SPEAKERS: usize = 16;
/// Most entries in `Status::features`, and the longest entry.
pub const MAX_FEATURES: usize = 16;
pub const MAX_FEATURE_CHARS: usize = 32;
pub const MAX_ERROR_MESSAGE_CHARS: usize = 200;
/// Largest JSON line on the Unix socket (either direction).
pub const MAX_LINE_BYTES: usize = 64 * 1024;
/// Timestamps are epoch milliseconds and must stay exact in JavaScript numbers.
pub const MAX_TIMESTAMP_MS: u64 = (1 << 53) - 1;
/// Prefix every meeting URL must have.
pub const MEET_URL_PREFIX: &str = "https://meet.google.com/";

// ── Features ─────────────────────────────────────────────────────────────────

/// The app accepts [`ExtensionMessage::SelfIdentified`].
pub const FEATURE_SELF_IDENTIFIED: &str = "self_identified";
/// The app accepts [`ExtensionMessage::SpeakersChanged`].
pub const FEATURE_SPEAKERS_CHANGED: &str = "speakers_changed";
/// The app accepts [`ExtensionMessage::ConsentNoticeSent`].
pub const FEATURE_CONSENT_NOTICE_SENT: &str = "consent_notice_sent";
/// The app accepts [`ExtensionMessage::MomentMarked`].
pub const FEATURE_MOMENT_MARKED: &str = "moment_marked";
/// The app accepts [`ExtensionMessage::PresentationChanged`].
pub const FEATURE_PRESENTATION_CHANGED: &str = "presentation_changed";
/// Optional messages this version of the app understands, advertised in
/// [`Status::features`]. New message types are additive within protocol version 1: the
/// extension sends one only when the last status listed it, and falls back to the
/// legacy messages otherwise (older apps reject unknown types).
pub const SUPPORTED_FEATURES: [&str; 5] = [
    FEATURE_SELF_IDENTIFIED,
    FEATURE_SPEAKERS_CHANGED,
    FEATURE_CONSENT_NOTICE_SENT,
    FEATURE_MOMENT_MARKED,
    FEATURE_PRESENTATION_CHANGED,
];

// ── Messages ─────────────────────────────────────────────────────────────────

/// What the extension sends (relayed unchanged by the host after validation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExtensionMessage {
    /// First message on a new port.
    Hello { extension_version: String },
    /// Asks for a [`Status`].
    GetStatus {},
    /// The person is now inside a call.
    MeetingStarted {
        meet_code: String,
        #[serde(default)]
        title: Option<String>,
        url: String,
        started_at: u64,
    },
    /// Current participant list (replaces the previous one).
    Participants {
        meet_code: String,
        names: Vec<String>,
    },
    /// The active speaker changed (`None`: nobody is speaking). Legacy single-speaker
    /// form, still sent to apps that do not advertise [`FEATURE_SPEAKERS_CHANGED`].
    SpeakerChanged {
        meet_code: String,
        #[serde(default)]
        name: Option<String>,
        at: u64,
    },
    /// Everyone speaking now (DOM order; empty: nobody). Needs [`FEATURE_SPEAKERS_CHANGED`].
    SpeakersChanged {
        meet_code: String,
        names: Vec<String>,
        at: u64,
    },
    /// The name Meet shows for the person using the extension. Needs
    /// [`FEATURE_SELF_IDENTIFIED`].
    SelfIdentified { meet_code: String, name: String },
    /// The person left the call.
    MeetingEnded { meet_code: String, at: u64 },
    /// The person sent the recording notice in the meeting chat at `sent_at` (the
    /// extension saw it appear), with `participants` (everyone else) in the call. Needs
    /// [`FEATURE_CONSENT_NOTICE_SENT`].
    ConsentNoticeSent {
        meet_code: String,
        sent_at: u64,
        participants: Vec<String>,
    },
    /// The person marked this moment of the meeting at `at_ms` (browser clock), with an
    /// optional `kind`. Needs [`FEATURE_MOMENT_MARKED`].
    MomentMarked {
        meet_code: String,
        at_ms: u64,
        kind: MomentKind,
    },
    /// Screen sharing changed at `at_ms`: someone started presenting (`presenter`, or
    /// `None` when the name could not be read) or nobody presents any more
    /// (`presenting: false`, never with a presenter). Needs
    /// [`FEATURE_PRESENTATION_CHANGED`].
    PresentationChanged {
        meet_code: String,
        at_ms: u64,
        presenting: bool,
        presenter: Option<String>,
    },
}

/// What a marked moment is about (chosen by the person when marking).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MomentKind {
    /// Just "this moment".
    #[default]
    None,
    Decision,
    Task,
    Important,
}

impl MomentKind {
    pub const ALL: [MomentKind; 4] = [
        MomentKind::None,
        MomentKind::Decision,
        MomentKind::Task,
        MomentKind::Important,
    ];

    /// Stable key (wire format and database).
    pub fn key(self) -> &'static str {
        match self {
            MomentKind::None => "none",
            MomentKind::Decision => "decision",
            MomentKind::Task => "task",
            MomentKind::Important => "important",
        }
    }

    /// The kind of a stored key (`None` for unknown keys).
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }
}

/// Why the app is not available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusReason {
    /// Nothing listens on the socket: Scrivano is closed or integration is off.
    AppNotRunning,
    /// Scrivano runs but its Terms of Use were not accepted yet: it records nothing
    /// (automatic starts are ignored) until the person accepts them in the app.
    TermsNotAccepted,
}

/// State of Scrivano as the extension shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub app_running: bool,
    pub recording: bool,
    pub auto_record_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StatusReason>,
    /// Optional messages the app understands (see [`SUPPORTED_FEATURES`]). Absent in
    /// statuses of older apps and of the host when the app does not answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Epoch ms the recording clock would read zero from (pauses excluded), so the
    /// extension can show the elapsed time. Only while the clock runs; absent in
    /// statuses of older apps, while paused, and when not recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_since_ms: Option<u64>,
}

impl Status {
    /// The answer of the host when the app does not answer.
    pub fn app_not_running() -> Self {
        Status {
            app_running: false,
            recording: false,
            auto_record_enabled: false,
            reason: Some(StatusReason::AppNotRunning),
            features: Vec::new(),
            recording_since_ms: None,
        }
    }
}

/// Typed error codes sent back to the extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnsupportedVersion,
    InvalidMessage,
    TooLarge,
    RateLimited,
    Internal,
}

/// What the app (or the host on its behalf) sends to the extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AppMessage {
    Status(Status),
    Error { code: ErrorCode, message: String },
}

impl AppMessage {
    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        let message: String = message.into();
        AppMessage::Error {
            code,
            message: message.chars().take(MAX_ERROR_MESSAGE_CHARS).collect(),
        }
    }
}

// ── Errors ───────────────────────────────────────────────────────────────────

/// Why a message was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    UnsupportedVersion(Option<u64>),
    Invalid(String),
    TooLarge(usize),
}

impl ProtocolError {
    pub fn code(&self) -> ErrorCode {
        match self {
            ProtocolError::UnsupportedVersion(_) => ErrorCode::UnsupportedVersion,
            ProtocolError::Invalid(_) => ErrorCode::InvalidMessage,
            ProtocolError::TooLarge(_) => ErrorCode::TooLarge,
        }
    }

    /// The error as a message for the extension.
    pub fn to_app_message(&self) -> AppMessage {
        AppMessage::error(self.code(), self.to_string())
    }
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::UnsupportedVersion(Some(v)) => {
                write!(
                    f,
                    "unsupported protocol version {v} (expected {PROTOCOL_VERSION})"
                )
            }
            ProtocolError::UnsupportedVersion(None) => write!(f, "missing protocol_version"),
            ProtocolError::Invalid(why) => write!(f, "invalid message: {why}"),
            ProtocolError::TooLarge(n) => write!(f, "message too large ({n} bytes)"),
        }
    }
}

impl std::error::Error for ProtocolError {}

fn invalid(why: impl Into<String>) -> ProtocolError {
    ProtocolError::Invalid(why.into())
}

// ── Validation ───────────────────────────────────────────────────────────────

/// `true` for a Meet code like `abc-defg-hij`.
pub fn is_meet_code(code: &str) -> bool {
    let parts: Vec<&str> = code.split('-').collect();
    parts.len() == 3
        && [3, 4, 3]
            .iter()
            .zip(&parts)
            .all(|(n, p)| p.len() == *n && p.bytes().all(|b| b.is_ascii_lowercase()))
}

fn check_text(
    field: &str,
    value: &str,
    max_chars: usize,
    allow_empty: bool,
) -> Result<(), ProtocolError> {
    if value.chars().any(char::is_control) {
        return Err(invalid(format!("{field} contains control characters")));
    }
    let trimmed = value.trim();
    if !allow_empty && trimmed.is_empty() {
        return Err(invalid(format!("{field} is empty")));
    }
    if value.chars().count() > max_chars {
        return Err(invalid(format!(
            "{field} is longer than {max_chars} characters"
        )));
    }
    Ok(())
}

fn check_code(code: &str) -> Result<(), ProtocolError> {
    if is_meet_code(code) {
        Ok(())
    } else {
        Err(invalid("meet_code is not a Meet code"))
    }
}

fn check_time(field: &str, ms: u64) -> Result<(), ProtocolError> {
    if ms == 0 || ms > MAX_TIMESTAMP_MS {
        Err(invalid(format!("{field} is out of range")))
    } else {
        Ok(())
    }
}

/// A participant list: at most [`MAX_PARTICIPANTS`] valid names.
fn check_names(names: &[String]) -> Result<(), ProtocolError> {
    if names.len() > MAX_PARTICIPANTS {
        return Err(invalid(format!(
            "more than {MAX_PARTICIPANTS} participants"
        )));
    }
    names
        .iter()
        .try_for_each(|n| check_text("name", n, MAX_NAME_CHARS, false))
}

impl ExtensionMessage {
    /// Checks every bound of the message.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            ExtensionMessage::Hello { extension_version } => check_text(
                "extension_version",
                extension_version,
                MAX_EXTENSION_VERSION_CHARS,
                false,
            ),
            ExtensionMessage::GetStatus {} => Ok(()),
            ExtensionMessage::MeetingStarted {
                meet_code,
                title,
                url,
                started_at,
            } => {
                check_code(meet_code)?;
                if let Some(title) = title {
                    check_text("title", title, MAX_TITLE_CHARS, true)?;
                }
                check_text("url", url, MAX_URL_CHARS, false)?;
                if !url.starts_with(MEET_URL_PREFIX) {
                    return Err(invalid("url is not a Google Meet address"));
                }
                check_time("started_at", *started_at)
            }
            ExtensionMessage::Participants { meet_code, names } => {
                check_code(meet_code)?;
                check_names(names)
            }
            ExtensionMessage::SpeakerChanged {
                meet_code,
                name,
                at,
            } => {
                check_code(meet_code)?;
                if let Some(name) = name {
                    check_text("name", name, MAX_NAME_CHARS, false)?;
                }
                check_time("at", *at)
            }
            ExtensionMessage::SpeakersChanged {
                meet_code,
                names,
                at,
            } => {
                check_code(meet_code)?;
                if names.len() > MAX_ACTIVE_SPEAKERS {
                    return Err(invalid(format!(
                        "more than {MAX_ACTIVE_SPEAKERS} active speakers"
                    )));
                }
                names
                    .iter()
                    .try_for_each(|n| check_text("name", n, MAX_NAME_CHARS, false))?;
                check_time("at", *at)
            }
            ExtensionMessage::SelfIdentified { meet_code, name } => {
                check_code(meet_code)?;
                check_text("name", name, MAX_NAME_CHARS, false)
            }
            ExtensionMessage::MeetingEnded { meet_code, at } => {
                check_code(meet_code)?;
                check_time("at", *at)
            }
            ExtensionMessage::ConsentNoticeSent {
                meet_code,
                sent_at,
                participants,
            } => {
                check_code(meet_code)?;
                check_time("sent_at", *sent_at)?;
                check_names(participants)
            }
            ExtensionMessage::MomentMarked {
                meet_code, at_ms, ..
            } => {
                check_code(meet_code)?;
                check_time("at_ms", *at_ms)
            }
            ExtensionMessage::PresentationChanged {
                meet_code,
                at_ms,
                presenting,
                presenter,
            } => {
                check_code(meet_code)?;
                check_time("at_ms", *at_ms)?;
                match presenter {
                    Some(_) if !presenting => Err(invalid("presenter while nobody presents")),
                    Some(name) => check_text("presenter", name, MAX_NAME_CHARS, false),
                    None => Ok(()),
                }
            }
        }
    }

    /// The message with names and title trimmed (after [`validate`](Self::validate)).
    pub fn normalized(self) -> Self {
        match self {
            ExtensionMessage::MeetingStarted {
                meet_code,
                title,
                url,
                started_at,
            } => ExtensionMessage::MeetingStarted {
                meet_code,
                title: title
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty()),
                url,
                started_at,
            },
            ExtensionMessage::Participants { meet_code, names } => ExtensionMessage::Participants {
                meet_code,
                names: unique_trimmed(names),
            },
            ExtensionMessage::SpeakersChanged {
                meet_code,
                names,
                at,
            } => ExtensionMessage::SpeakersChanged {
                meet_code,
                names: unique_trimmed(names),
                at,
            },
            ExtensionMessage::ConsentNoticeSent {
                meet_code,
                sent_at,
                participants,
            } => ExtensionMessage::ConsentNoticeSent {
                meet_code,
                sent_at,
                participants: unique_trimmed(participants),
            },
            ExtensionMessage::SelfIdentified { meet_code, name } => {
                ExtensionMessage::SelfIdentified {
                    meet_code,
                    name: name.trim().to_string(),
                }
            }
            ExtensionMessage::SpeakerChanged {
                meet_code,
                name,
                at,
            } => ExtensionMessage::SpeakerChanged {
                meet_code,
                name: name.map(|n| n.trim().to_string()),
                at,
            },
            ExtensionMessage::PresentationChanged {
                meet_code,
                at_ms,
                presenting,
                presenter,
            } => ExtensionMessage::PresentationChanged {
                meet_code,
                at_ms,
                presenting,
                presenter: presenter.map(|n| n.trim().to_string()),
            },
            other => other,
        }
    }
}

/// Trimmed names without repeats, in their first order.
fn unique_trimmed(names: Vec<String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::with_capacity(names.len());
    for name in names.into_iter().map(|n| n.trim().to_string()) {
        if !unique.contains(&name) {
            unique.push(name);
        }
    }
    unique
}

impl AppMessage {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            AppMessage::Status(status) => {
                if status.features.len() > MAX_FEATURES {
                    return Err(invalid(format!("more than {MAX_FEATURES} features")));
                }
                if let Some(since) = status.recording_since_ms {
                    check_time("recording_since_ms", since)?;
                }
                status
                    .features
                    .iter()
                    .try_for_each(|f| check_text("feature", f, MAX_FEATURE_CHARS, false))
            }
            AppMessage::Error { message, .. } => {
                if message.chars().count() > MAX_ERROR_MESSAGE_CHARS {
                    Err(invalid("error message too long"))
                } else {
                    Ok(())
                }
            }
        }
    }
}

// ── Encoding ─────────────────────────────────────────────────────────────────

/// Splits `protocol_version` off a JSON object. The rest is the tagged message.
fn split_envelope(bytes: &[u8], max: usize) -> Result<Value, ProtocolError> {
    if bytes.len() > max {
        return Err(ProtocolError::TooLarge(bytes.len()));
    }
    let mut value: Value =
        serde_json::from_slice(bytes).map_err(|e| invalid(format!("not JSON: {e}")))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| invalid("not a JSON object"))?;
    let version = object.remove("protocol_version");
    match version.as_ref().map(Value::as_u64) {
        Some(Some(v)) if v == u64::from(PROTOCOL_VERSION) => Ok(value),
        Some(Some(v)) => Err(ProtocolError::UnsupportedVersion(Some(v))),
        _ => Err(ProtocolError::UnsupportedVersion(None)),
    }
}

/// Parses and validates a message from the extension.
pub fn decode_extension_message(bytes: &[u8]) -> Result<ExtensionMessage, ProtocolError> {
    let value = split_envelope(bytes, MAX_LINE_BYTES)?;
    let message: ExtensionMessage =
        serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
    message.validate()?;
    Ok(message.normalized())
}

/// Parses and validates a message from the app.
pub fn decode_app_message(bytes: &[u8]) -> Result<AppMessage, ProtocolError> {
    let value = split_envelope(bytes, MAX_LINE_BYTES)?;
    let message: AppMessage = serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
    message.validate()?;
    Ok(message)
}

fn encode_value<T: Serialize>(message: &T) -> String {
    let mut value = serde_json::to_value(message).unwrap_or(Value::Null);
    if let Some(object) = value.as_object_mut() {
        object.insert("protocol_version".into(), Value::from(PROTOCOL_VERSION));
    }
    value.to_string()
}

/// One JSON object (no trailing newline) with `protocol_version`.
pub fn encode_extension_message(message: &ExtensionMessage) -> String {
    encode_value(message)
}

/// One JSON object (no trailing newline) with `protocol_version`.
pub fn encode_app_message(message: &AppMessage) -> String {
    encode_value(message)
}

// ── Socket path ──────────────────────────────────────────────────────────────

/// Where the app listens: [`SOCKET_ENV`] if set, else `$XDG_RUNTIME_DIR/scrivano/bridge.sock`.
/// `None` without a runtime dir: the socket never goes to a shared place like `/tmp`.
///
/// Inside a snap, snapd sets `XDG_RUNTIME_DIR=/run/user/<uid>/snap.<name>` for every app
/// of the snap, so the app and the `bridge` app of the same snap agree on it.
pub fn socket_path_from(
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    if let Some(path) = env(SOCKET_ENV).filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    let runtime = env("XDG_RUNTIME_DIR").filter(|p| !p.is_empty())?;
    let runtime = std::path::PathBuf::from(runtime);
    if !runtime.is_absolute() {
        return None;
    }
    Some(runtime.join("scrivano").join(SOCKET_FILE))
}

/// [`socket_path_from`] with the process environment.
pub fn socket_path() -> Option<std::path::PathBuf> {
    socket_path_from(|key| std::env::var_os(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "abc-defg-hij";

    fn line(json: &str) -> Result<ExtensionMessage, ProtocolError> {
        decode_extension_message(json.as_bytes())
    }

    fn roundtrip(message: ExtensionMessage) {
        let text = encode_extension_message(&message);
        assert!(text.contains("\"protocol_version\":1"), "{text}");
        assert_eq!(line(&text).expect("decodes"), message);
    }

    #[test]
    fn every_extension_message_roundtrips() {
        roundtrip(ExtensionMessage::Hello {
            extension_version: "0.1.0".into(),
        });
        roundtrip(ExtensionMessage::GetStatus {});
        roundtrip(ExtensionMessage::MeetingStarted {
            meet_code: CODE.into(),
            title: Some("Weekly sync".into()),
            url: "https://meet.google.com/abc-defg-hij".into(),
            started_at: 1_765_800_000_000,
        });
        roundtrip(ExtensionMessage::Participants {
            meet_code: CODE.into(),
            names: vec!["Laura Pérez".into(), "Ana".into()],
        });
        roundtrip(ExtensionMessage::SpeakerChanged {
            meet_code: CODE.into(),
            name: None,
            at: 1,
        });
        roundtrip(ExtensionMessage::MeetingEnded {
            meet_code: CODE.into(),
            at: 2,
        });
    }

    #[test]
    fn wire_format_is_tagged_snake_case() {
        let text = encode_extension_message(&ExtensionMessage::SpeakerChanged {
            meet_code: CODE.into(),
            name: Some("Laura".into()),
            at: 5,
        });
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["type"], "speaker_changed");
        assert_eq!(value["name"], "Laura");
        let status = encode_app_message(&AppMessage::Status(Status::app_not_running()));
        let value: Value = serde_json::from_str(&status).expect("json");
        assert_eq!(value["type"], "status");
        assert_eq!(value["reason"], "app_not_running");
        assert_eq!(value["app_running"], false);
    }

    #[test]
    fn app_messages_roundtrip() {
        for message in [
            AppMessage::Status(Status {
                app_running: true,
                recording: true,
                auto_record_enabled: false,
                reason: None,
                features: vec![FEATURE_SPEAKERS_CHANGED.into()],
                recording_since_ms: None,
            }),
            AppMessage::Status(Status::app_not_running()),
            AppMessage::error(ErrorCode::RateLimited, "slow down"),
        ] {
            let text = encode_app_message(&message);
            assert_eq!(
                decode_app_message(text.as_bytes()).expect("decodes"),
                message
            );
        }
    }

    #[test]
    fn version_and_type_are_enforced() {
        assert_eq!(
            line(r#"{"type":"get_status"}"#),
            Err(ProtocolError::UnsupportedVersion(None))
        );
        assert_eq!(
            line(r#"{"protocol_version":2,"type":"get_status"}"#),
            Err(ProtocolError::UnsupportedVersion(Some(2)))
        );
        assert_eq!(
            line(r#"{"protocol_version":"1","type":"get_status"}"#).map_err(|e| e.code()),
            Err(ErrorCode::UnsupportedVersion)
        );
        for bad in [
            r#"{"protocol_version":1,"type":"launch_missiles"}"#,
            r#"{"protocol_version":1}"#,
            r#"{"protocol_version":1,"type":"get_status","extra":1}"#,
            r#"{"protocol_version":1,"type":"meeting_ended","meet_code":"abc-defg-hij","at":"x"}"#,
            r#"[1,2]"#,
            "not json",
            "",
        ] {
            assert_eq!(
                line(bad).map_err(|e| e.code()),
                Err(ErrorCode::InvalidMessage),
                "{bad}"
            );
        }
    }

    #[test]
    fn meet_codes_are_checked() {
        assert!(is_meet_code("abc-defg-hij"));
        for bad in [
            "abc-defg-hi",
            "ABC-defg-hij",
            "abc_defg_hij",
            "abc-defg-hij-x",
            "",
            "ábc-defg-hij",
        ] {
            assert!(!is_meet_code(bad), "{bad}");
        }
        let started = |code: &str, url: &str| ExtensionMessage::MeetingStarted {
            meet_code: code.into(),
            title: None,
            url: url.into(),
            started_at: 1,
        };
        assert!(started(CODE, "https://meet.google.com/abc-defg-hij")
            .validate()
            .is_ok());
        assert!(started("x", "https://meet.google.com/x")
            .validate()
            .is_err());
        assert!(started(CODE, "https://evil.example/abc-defg-hij")
            .validate()
            .is_err());
        assert!(started(CODE, "http://meet.google.com/abc-defg-hij")
            .validate()
            .is_err());
    }

    #[test]
    fn string_bounds_are_exact() {
        let name = |n: usize| ExtensionMessage::SpeakerChanged {
            meet_code: CODE.into(),
            name: Some("é".repeat(n)),
            at: 1,
        };
        assert!(name(MAX_NAME_CHARS).validate().is_ok());
        assert!(name(MAX_NAME_CHARS + 1).validate().is_err());
        let title = |n: usize| ExtensionMessage::MeetingStarted {
            meet_code: CODE.into(),
            title: Some("t".repeat(n)),
            url: format!("{MEET_URL_PREFIX}{CODE}"),
            started_at: 1,
        };
        assert!(title(MAX_TITLE_CHARS).validate().is_ok());
        assert!(title(MAX_TITLE_CHARS + 1).validate().is_err());
        let url = ExtensionMessage::MeetingStarted {
            meet_code: CODE.into(),
            title: None,
            url: format!("{MEET_URL_PREFIX}{}", "a".repeat(MAX_URL_CHARS)),
            started_at: 1,
        };
        assert!(url.validate().is_err());
        let version = ExtensionMessage::Hello {
            extension_version: "1".repeat(MAX_EXTENSION_VERSION_CHARS + 1),
        };
        assert!(version.validate().is_err());
    }

    #[test]
    fn names_reject_control_characters_and_blanks() {
        for bad in ["", "   ", "Ana\u{0}", "Ana\nBob", "\u{1b}[31m"] {
            let message = ExtensionMessage::SpeakerChanged {
                meet_code: CODE.into(),
                name: Some(bad.into()),
                at: 1,
            };
            assert!(message.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn participant_lists_are_bounded_and_deduplicated() {
        let list = |n: usize| ExtensionMessage::Participants {
            meet_code: CODE.into(),
            names: (0..n).map(|i| format!("P{i}")).collect(),
        };
        assert!(list(MAX_PARTICIPANTS).validate().is_ok());
        assert!(list(MAX_PARTICIPANTS + 1).validate().is_err());
        let decoded = line(
            r#"{"protocol_version":1,"type":"participants","meet_code":"abc-defg-hij","names":[" Ana ","Ana","Bob"]}"#,
        )
        .expect("valid");
        assert_eq!(
            decoded,
            ExtensionMessage::Participants {
                meet_code: CODE.into(),
                names: vec!["Ana".into(), "Bob".into()],
            }
        );
    }

    #[test]
    fn timestamps_are_bounded() {
        let ended = |at: u64| ExtensionMessage::MeetingEnded {
            meet_code: CODE.into(),
            at,
        };
        assert!(ended(0).validate().is_err());
        assert!(ended(MAX_TIMESTAMP_MS).validate().is_ok());
        assert!(ended(MAX_TIMESTAMP_MS + 1).validate().is_err());
        assert!(line(
            r#"{"protocol_version":1,"type":"meeting_ended","meet_code":"abc-defg-hij","at":-5}"#
        )
        .is_err());
    }

    #[test]
    fn oversized_lines_are_rejected_before_parsing() {
        let big = vec![b' '; MAX_LINE_BYTES + 1];
        assert_eq!(
            decode_extension_message(&big),
            Err(ProtocolError::TooLarge(MAX_LINE_BYTES + 1))
        );
        assert_eq!(ProtocolError::TooLarge(1).code(), ErrorCode::TooLarge);
    }

    #[test]
    fn error_messages_are_truncated() {
        let AppMessage::Error { message, .. } =
            AppMessage::error(ErrorCode::Internal, "x".repeat(1000))
        else {
            panic!("error expected");
        };
        assert_eq!(message.chars().count(), MAX_ERROR_MESSAGE_CHARS);
    }

    #[test]
    fn new_messages_roundtrip_and_use_snake_case_tags() {
        roundtrip(ExtensionMessage::SelfIdentified {
            meet_code: CODE.into(),
            name: "Gustavo".into(),
        });
        roundtrip(ExtensionMessage::SpeakersChanged {
            meet_code: CODE.into(),
            names: vec!["Ana".into(), "Luis".into()],
            at: 7,
        });
        roundtrip(ExtensionMessage::SpeakersChanged {
            meet_code: CODE.into(),
            names: vec![],
            at: 8,
        });
        let text = encode_extension_message(&ExtensionMessage::SpeakersChanged {
            meet_code: CODE.into(),
            names: vec!["Ana".into()],
            at: 5,
        });
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["type"], "speakers_changed");
        assert_eq!(value["names"][0], "Ana");
        let text = encode_extension_message(&ExtensionMessage::SelfIdentified {
            meet_code: CODE.into(),
            name: "Gus".into(),
        });
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["type"], "self_identified");
    }

    #[test]
    fn speaker_sets_are_bounded_trimmed_and_deduplicated() {
        let set = |n: usize| ExtensionMessage::SpeakersChanged {
            meet_code: CODE.into(),
            names: (0..n).map(|i| format!("P{i}")).collect(),
            at: 1,
        };
        assert!(set(MAX_ACTIVE_SPEAKERS).validate().is_ok());
        assert!(set(MAX_ACTIVE_SPEAKERS + 1).validate().is_err());
        for bad in ["", "  ", "Ana\n"] {
            let message = ExtensionMessage::SpeakersChanged {
                meet_code: CODE.into(),
                names: vec![bad.into()],
                at: 1,
            };
            assert!(message.validate().is_err(), "{bad:?}");
        }
        let decoded = line(
            r#"{"protocol_version":1,"type":"speakers_changed","meet_code":"abc-defg-hij","names":[" Ana ","Ana","Luis"],"at":3}"#,
        )
        .expect("valid");
        assert_eq!(
            decoded,
            ExtensionMessage::SpeakersChanged {
                meet_code: CODE.into(),
                names: vec!["Ana".into(), "Luis".into()],
                at: 3,
            }
        );
        assert!(line(
            r#"{"protocol_version":1,"type":"speakers_changed","meet_code":"abc-defg-hij","names":["A"],"at":0}"#
        )
        .is_err());
    }

    #[test]
    fn self_names_are_checked_and_trimmed() {
        let named = |name: &str| ExtensionMessage::SelfIdentified {
            meet_code: CODE.into(),
            name: name.into(),
        };
        assert!(named("").validate().is_err());
        assert!(named("Ana\u{0}").validate().is_err());
        assert!(named(&"é".repeat(MAX_NAME_CHARS + 1)).validate().is_err());
        assert!(named("x").validate().is_ok());
        assert!(ExtensionMessage::SelfIdentified {
            meet_code: "nope".into(),
            name: "Ana".into(),
        }
        .validate()
        .is_err());
        assert_eq!(
            line(r#"{"protocol_version":1,"type":"self_identified","meet_code":"abc-defg-hij","name":"  Gus "}"#)
                .expect("valid"),
            named("Gus")
        );
    }

    #[test]
    fn status_advertises_features_and_stays_compatible() {
        let status = Status {
            features: SUPPORTED_FEATURES.iter().map(|f| f.to_string()).collect(),
            ..Status::app_not_running()
        };
        let text = encode_app_message(&AppMessage::Status(status.clone()));
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["features"][0], FEATURE_SELF_IDENTIFIED);
        assert_eq!(value["features"][1], FEATURE_SPEAKERS_CHANGED);
        assert_eq!(
            decode_app_message(text.as_bytes()).expect("decodes"),
            AppMessage::Status(status)
        );
        // A status from an older app (no `features`) still decodes, with none.
        let old = r#"{"protocol_version":1,"type":"status","app_running":true,"recording":false,"auto_record_enabled":false}"#;
        let AppMessage::Status(old) = decode_app_message(old.as_bytes()).expect("old status")
        else {
            panic!("status expected");
        };
        assert!(old.features.is_empty());
        // Without features nothing new is written (older extensions see the same JSON).
        let plain = encode_app_message(&AppMessage::Status(Status::app_not_running()));
        assert!(!plain.contains("features"), "{plain}");
        // Bounded like everything else.
        let many = Status {
            features: (0..=MAX_FEATURES).map(|i| format!("f{i}")).collect(),
            ..Status::app_not_running()
        };
        assert!(AppMessage::Status(many).validate().is_err());
        let long = Status {
            features: vec!["x".repeat(MAX_FEATURE_CHARS + 1)],
            ..Status::app_not_running()
        };
        assert!(AppMessage::Status(long).validate().is_err());
    }

    #[test]
    fn consent_notices_roundtrip_bounded_trimmed_and_deduplicated() {
        roundtrip(ExtensionMessage::ConsentNoticeSent {
            meet_code: CODE.into(),
            sent_at: 1_765_800_000_000,
            participants: vec!["Ana".into(), "Luis".into()],
        });
        roundtrip(ExtensionMessage::ConsentNoticeSent {
            meet_code: CODE.into(),
            sent_at: 1,
            participants: vec![],
        });
        let text = encode_extension_message(&ExtensionMessage::ConsentNoticeSent {
            meet_code: CODE.into(),
            sent_at: 5,
            participants: vec!["Ana".into()],
        });
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["type"], "consent_notice_sent");
        assert_eq!(value["sent_at"], 5);
        assert_eq!(value["participants"][0], "Ana");
        let notice = |n: usize, at: u64| ExtensionMessage::ConsentNoticeSent {
            meet_code: CODE.into(),
            sent_at: at,
            participants: (0..n).map(|i| format!("P{i}")).collect(),
        };
        assert!(notice(MAX_PARTICIPANTS, 1).validate().is_ok());
        assert!(notice(MAX_PARTICIPANTS + 1, 1).validate().is_err());
        assert!(notice(1, 0).validate().is_err());
        assert!(notice(1, MAX_TIMESTAMP_MS + 1).validate().is_err());
        for bad in ["", " ", "Ana\n"] {
            let message = ExtensionMessage::ConsentNoticeSent {
                meet_code: CODE.into(),
                sent_at: 1,
                participants: vec![bad.into()],
            };
            assert!(message.validate().is_err(), "{bad:?}");
        }
        assert!(ExtensionMessage::ConsentNoticeSent {
            meet_code: "nope".into(),
            sent_at: 1,
            participants: vec![],
        }
        .validate()
        .is_err());
        assert_eq!(
            line(
                r#"{"protocol_version":1,"type":"consent_notice_sent","meet_code":"abc-defg-hij","sent_at":3,"participants":[" Ana ","Ana","Luis"]}"#
            )
            .expect("valid"),
            ExtensionMessage::ConsentNoticeSent {
                meet_code: CODE.into(),
                sent_at: 3,
                participants: vec!["Ana".into(), "Luis".into()],
            }
        );
        // Every field is required; nothing else is accepted.
        for bad in [
            r#"{"protocol_version":1,"type":"consent_notice_sent","meet_code":"abc-defg-hij","sent_at":3}"#,
            r#"{"protocol_version":1,"type":"consent_notice_sent","meet_code":"abc-defg-hij","participants":[]}"#,
            r#"{"protocol_version":1,"type":"consent_notice_sent","meet_code":"abc-defg-hij","sent_at":3,"participants":[],"text":"x"}"#,
        ] {
            assert!(line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_consent_notice_is_an_advertised_feature() {
        assert_eq!(FEATURE_CONSENT_NOTICE_SENT, "consent_notice_sent");
        assert!(SUPPORTED_FEATURES.contains(&FEATURE_CONSENT_NOTICE_SENT));
        assert!(SUPPORTED_FEATURES.len() <= MAX_FEATURES);
        assert!(SUPPORTED_FEATURES
            .iter()
            .all(|f| f.chars().count() <= MAX_FEATURE_CHARS));
    }

    #[test]
    fn moment_marks_roundtrip_and_are_bounded() {
        for kind in [
            MomentKind::None,
            MomentKind::Decision,
            MomentKind::Task,
            MomentKind::Important,
        ] {
            roundtrip(ExtensionMessage::MomentMarked {
                meet_code: CODE.into(),
                at_ms: 1_765_800_000_000,
                kind,
            });
        }
        let text = encode_extension_message(&ExtensionMessage::MomentMarked {
            meet_code: CODE.into(),
            at_ms: 7,
            kind: MomentKind::Decision,
        });
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["type"], "moment_marked");
        assert_eq!(value["at_ms"], 7);
        assert_eq!(value["kind"], "decision");
        let mark = |code: &str, at_ms: u64| ExtensionMessage::MomentMarked {
            meet_code: code.into(),
            at_ms,
            kind: MomentKind::None,
        };
        assert!(mark(CODE, 1).validate().is_ok());
        assert!(mark(CODE, 0).validate().is_err());
        assert!(mark(CODE, MAX_TIMESTAMP_MS + 1).validate().is_err());
        assert!(mark("nope", 1).validate().is_err());
        assert_eq!(
            line(r#"{"protocol_version":1,"type":"moment_marked","meet_code":"abc-defg-hij","at_ms":3,"kind":"task"}"#)
                .expect("valid"),
            ExtensionMessage::MomentMarked {
                meet_code: CODE.into(),
                at_ms: 3,
                kind: MomentKind::Task,
            }
        );
        for bad in [
            r#"{"protocol_version":1,"type":"moment_marked","meet_code":"abc-defg-hij","at_ms":3,"kind":"urgent"}"#,
            r#"{"protocol_version":1,"type":"moment_marked","meet_code":"abc-defg-hij","at_ms":3}"#,
            r#"{"protocol_version":1,"type":"moment_marked","meet_code":"abc-defg-hij","kind":"task"}"#,
            r#"{"protocol_version":1,"type":"moment_marked","meet_code":"abc-defg-hij","at_ms":3,"kind":"task","label":"x"}"#,
        ] {
            assert!(line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn presentation_changes_roundtrip_bounded_and_trimmed() {
        roundtrip(ExtensionMessage::PresentationChanged {
            meet_code: CODE.into(),
            at_ms: 1_765_800_000_000,
            presenting: true,
            presenter: Some("Ana".into()),
        });
        roundtrip(ExtensionMessage::PresentationChanged {
            meet_code: CODE.into(),
            at_ms: 1,
            presenting: true,
            presenter: None,
        });
        roundtrip(ExtensionMessage::PresentationChanged {
            meet_code: CODE.into(),
            at_ms: 1,
            presenting: false,
            presenter: None,
        });
        let change = |presenting: bool, presenter: Option<&str>, at_ms: u64| {
            ExtensionMessage::PresentationChanged {
                meet_code: CODE.into(),
                at_ms,
                presenting,
                presenter: presenter.map(str::to_string),
            }
        };
        assert!(change(true, Some(&"x".repeat(MAX_NAME_CHARS)), 1)
            .validate()
            .is_ok());
        assert!(change(true, Some(&"x".repeat(MAX_NAME_CHARS + 1)), 1)
            .validate()
            .is_err());
        assert!(change(true, Some(" "), 1).validate().is_err());
        assert!(change(true, Some("Ana\n"), 1).validate().is_err());
        assert!(change(true, None, 0).validate().is_err());
        // Nobody presenting has no presenter.
        assert!(change(false, Some("Ana"), 1).validate().is_err());
        assert_eq!(
            line(r#"{"protocol_version":1,"type":"presentation_changed","meet_code":"abc-defg-hij","at_ms":3,"presenting":true,"presenter":" Ana "}"#)
                .expect("valid"),
            change(true, Some("Ana"), 3)
        );
        assert_eq!(
            line(r#"{"protocol_version":1,"type":"presentation_changed","meet_code":"abc-defg-hij","at_ms":3,"presenting":false,"presenter":null}"#)
                .expect("valid"),
            change(false, None, 3)
        );
        for bad in [
            r#"{"protocol_version":1,"type":"presentation_changed","meet_code":"abc-defg-hij","at_ms":3,"presenter":null}"#,
            r#"{"protocol_version":1,"type":"presentation_changed","meet_code":"abc-defg-hij","presenting":false,"presenter":null}"#,
            r#"{"protocol_version":1,"type":"presentation_changed","meet_code":"abc-defg-hij","at_ms":3,"presenting":"yes","presenter":null}"#,
            r#"{"protocol_version":1,"type":"presentation_changed","meet_code":"abc-defg-hij","at_ms":3,"presenting":true,"presenter":null,"x":1}"#,
        ] {
            assert!(line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn recording_since_is_optional_and_bounded() {
        let mut status = Status::app_not_running();
        let plain = encode_app_message(&AppMessage::Status(status.clone()));
        assert!(!plain.contains("recording_since_ms"), "absent when unknown");
        status.recording_since_ms = Some(1_765_800_000_000);
        let text = encode_app_message(&AppMessage::Status(status.clone()));
        assert_eq!(
            decode_app_message(text.as_bytes()).expect("decodes"),
            AppMessage::Status(status.clone())
        );
        status.recording_since_ms = Some(0);
        assert!(AppMessage::Status(status.clone()).validate().is_err());
        status.recording_since_ms = Some(MAX_TIMESTAMP_MS + 1);
        assert!(AppMessage::Status(status).validate().is_err());
    }

    #[test]
    fn terms_not_accepted_is_a_status_reason() {
        let status = Status {
            app_running: true,
            recording: false,
            auto_record_enabled: false,
            reason: Some(StatusReason::TermsNotAccepted),
            features: vec![],
            recording_since_ms: None,
        };
        let text = encode_app_message(&AppMessage::Status(status.clone()));
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["reason"], "terms_not_accepted");
        assert_eq!(
            decode_app_message(text.as_bytes()).expect("decodes"),
            AppMessage::Status(status)
        );
    }

    #[test]
    fn moments_and_presentations_are_advertised_features() {
        assert_eq!(FEATURE_MOMENT_MARKED, "moment_marked");
        assert_eq!(FEATURE_PRESENTATION_CHANGED, "presentation_changed");
        assert!(SUPPORTED_FEATURES.contains(&FEATURE_MOMENT_MARKED));
        assert!(SUPPORTED_FEATURES.contains(&FEATURE_PRESENTATION_CHANGED));
        assert!(SUPPORTED_FEATURES.len() <= MAX_FEATURES);
    }

    #[test]
    fn socket_path_needs_an_absolute_runtime_dir() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| std::ffi::OsString::from(v))
            }
        };
        assert_eq!(
            socket_path_from(env(&[("XDG_RUNTIME_DIR", "/run/user/1000")])),
            Some("/run/user/1000/scrivano/bridge.sock".into())
        );
        assert_eq!(
            socket_path_from(env(&[("XDG_RUNTIME_DIR", "/run/user/1000/snap.scrivano")])),
            Some("/run/user/1000/snap.scrivano/scrivano/bridge.sock".into())
        );
        assert_eq!(socket_path_from(env(&[])), None);
        assert_eq!(
            socket_path_from(env(&[("XDG_RUNTIME_DIR", "relative")])),
            None
        );
        assert_eq!(
            socket_path_from(env(&[
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
                (SOCKET_ENV, "/tmp/x.sock")
            ])),
            Some("/tmp/x.sock".into())
        );
    }
}
