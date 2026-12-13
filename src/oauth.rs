//! OAuth 2.0 authorization code flow with PKCE (RFC 7636) for desktop apps
//! (RFC 8252): the browser sends the code back to a one-shot listener on
//! `127.0.0.1` with a random port.
//!
//! * The verifier and the `state` come from the system's secure random source.
//! * The listener binds only to the loopback interface, accepts exactly one callback
//!   on the expected path, rejects a wrong `state`, and gives up after a time limit
//!   (or when the person cancels).
//! * Nothing here logs codes, verifiers or keys.
//!
//! Used by "Sign in with OpenRouter" ([`openrouter_auth_url`], [`exchange_openrouter_code`]).

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{json, Value};

/// How long the browser has to come back with the code.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Path the browser is sent back to by OpenRouter (`/callback/<state>`).
pub const CALLBACK_PATH: &str = "/callback";

/// Characters allowed in a PKCE verifier (RFC 7636 §4.1, "unreserved").
const UNRESERVED: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";

/// A failed sign-in. `Display` is shown to the person (interface language).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthError {
    /// The secure random source failed.
    Random,
    /// The loopback listener could not be opened.
    Listener,
    /// Nobody came back in time.
    TimedOut,
    /// The person cancelled in Scrivano.
    Cancelled,
    /// The callback carried another `state` (possible forgery): nothing is exchanged.
    StateMismatch,
    /// The provider sent an error instead of a code (for example, access denied).
    Denied,
    /// The code could not be exchanged.
    Exchange(Option<u16>),
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OAuthError::Random | OAuthError::Listener => f.write_str(tr!(
                es: "No se pudo preparar el inicio de sesión en este equipo. Inténtalo de nuevo.",
                en: "Sign-in could not be prepared on this computer. Try again."
            )),
            OAuthError::TimedOut => f.write_str(tr!(
                es: "El inicio de sesión tardó demasiado (más de 5 minutos). Inténtalo de nuevo.",
                en: "Sign-in took too long (more than 5 minutes). Try again."
            )),
            OAuthError::Cancelled => f.write_str(tr!(
                es: "Cancelaste el inicio de sesión.",
                en: "You cancelled the sign-in."
            )),
            OAuthError::StateMismatch => f.write_str(tr!(
                es: "La respuesta del navegador no corresponde a este inicio de sesión y se ha \
                 descartado. Vuelve a intentarlo.",
                en: "The browser's answer does not belong to this sign-in and was discarded. \
                 Try again."
            )),
            OAuthError::Denied => f.write_str(tr!(
                es: "El proveedor no concedió el acceso.",
                en: "The provider did not grant access."
            )),
            OAuthError::Exchange(Some(code)) => f.write_str(&trf!(
                es: "No se pudo obtener la clave del proveedor (error {code}).",
                en: "Could not get the key from the provider (error {code})."
            )),
            OAuthError::Exchange(None) => f.write_str(tr!(
                es: "No se pudo obtener la clave del proveedor. Comprueba la conexión a internet.",
                en: "Could not get the key from the provider. Check the internet connection."
            )),
        }
    }
}

impl std::error::Error for OAuthError {}

// ── PKCE ─────────────────────────────────────────────────────────────────────

/// Base64url without padding (RFC 4648 §5), as PKCE requires.
pub fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let chars = chunk.len() + 1;
        for i in 0..chars {
            let index = (n >> (18 - 6 * i)) & 0x3f;
            out.push(char::from(ALPHABET[index as usize]));
        }
    }
    out
}

/// Decodes base64url, with or without padding (`None` when malformed).
pub fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    // A single leftover character cannot encode a whole byte.
    (bits < 6).then_some(out)
}

/// `BASE64URL(SHA256(verifier))`: the `S256` code challenge.
pub fn challenge_s256(verifier: &str) -> String {
    base64url(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()).as_ref())
}

fn random_bytes<const N: usize>() -> Result<[u8; N], OAuthError> {
    let mut buf = [0u8; N];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| OAuthError::Random)?;
    Ok(buf)
}

/// A fresh 64-character verifier from the unreserved alphabet.
///
/// # Errors
/// The secure random source failed.
pub fn generate_verifier() -> Result<String, OAuthError> {
    let bytes = random_bytes::<64>()?;
    // 66 = 256 mod 66 == 58: reject the top values to avoid a modulo bias.
    let limit = 256 - (256 % UNRESERVED.len());
    let mut out = String::with_capacity(64);
    let mut extra = Vec::new();
    for b in bytes.iter().copied().chain(std::iter::from_fn(|| {
        if extra.is_empty() {
            extra = random_bytes::<32>().ok()?.to_vec();
        }
        extra.pop()
    })) {
        if usize::from(b) < limit {
            out.push(char::from(UNRESERVED[usize::from(b) % UNRESERVED.len()]));
        }
        if out.len() == 64 {
            return Ok(out);
        }
    }
    Err(OAuthError::Random)
}

/// A fresh `state` value (32 random bytes, base64url).
///
/// # Errors
/// The secure random source failed.
pub fn generate_state() -> Result<String, OAuthError> {
    Ok(base64url(&random_bytes::<32>()?))
}

/// Percent-encodes a query value (RFC 3986 unreserved characters stay).
pub fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if UNRESERVED.contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode_query_value(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = value.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

// ── Loopback listener ────────────────────────────────────────────────────────

/// The authorization code and what came with it.
#[derive(Clone, PartialEq, Eq)]
pub struct CodeGrant {
    pub code: String,
    /// `client_id` issued by a dynamic registration (Sign in with ChatGPT).
    pub client_id: Option<String>,
    /// Space-separated scopes, when the server sends them.
    pub scope: Option<String>,
}

impl std::fmt::Debug for CodeGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeGrant")
            .field("code", &"<redacted>")
            .field("client_id", &self.client_id)
            .field("scope", &self.scope)
            .finish()
    }
}

/// What the browser brought back on the callback path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Callback {
    Code(CodeGrant),
    Error,
    /// Another path (`/favicon.ico`…): answered with 404, the wait goes on.
    Ignored,
}

/// Reads the request line target of a callback on `callback_path`:
/// `<callback_path>/<state>?code=…` or `<callback_path>?code=…&state=…` (standard
/// OAuth servers).
///
/// # Errors
/// [`OAuthError::StateMismatch`] when the callback path is used with another state.
pub fn parse_callback(
    target: &str,
    callback_path: &str,
    expected_state: &str,
) -> Result<Callback, OAuthError> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let Some(rest) = path.strip_prefix(callback_path) else {
        return Ok(Callback::Ignored);
    };
    let path_state = rest.strip_prefix('/').filter(|s| !s.is_empty());
    if !rest.is_empty() && path_state.is_none() {
        return Ok(Callback::Ignored);
    }
    let mut code = None;
    let mut client_id = None;
    let mut scope = None;
    let mut query_state = None;
    let mut error = false;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = decode_query_value(value);
        match key {
            "code" => code = value,
            "state" => query_state = value,
            "client_id" => client_id = value,
            "scope" => scope = value,
            "error" => error = true,
            _ => {}
        }
    }
    let state = path_state.map(str::to_string).or(query_state);
    if !state
        .as_deref()
        .is_some_and(|s| constant_time_eq(s.as_bytes(), expected_state.as_bytes()))
    {
        return Err(OAuthError::StateMismatch);
    }
    if error {
        return Ok(Callback::Error);
    }
    match code.filter(|c| !c.is_empty()) {
        Some(code) => Ok(Callback::Code(CodeGrant {
            code,
            client_id: client_id.filter(|c| !c.is_empty()),
            scope,
        })),
        None => Ok(Callback::Error),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// One-shot callback listener on `127.0.0.1` with a port chosen by the system.
pub struct LoopbackListener {
    listener: TcpListener,
    port: u16,
}

impl LoopbackListener {
    /// Binds `127.0.0.1:0`. Never another interface.
    ///
    /// # Errors
    /// [`OAuthError::Listener`] when the port cannot be opened.
    pub fn bind() -> Result<Self, OAuthError> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .map_err(|_| OAuthError::Listener)?;
        let port = listener
            .local_addr()
            .map_err(|_| OAuthError::Listener)?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|_| OAuthError::Listener)?;
        Ok(Self { listener, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The address the listener is bound to.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.listener.local_addr().ok()
    }

    /// `http://localhost:<port>/callback/<state>` (OpenRouter).
    pub fn callback_url(&self, state: &str) -> String {
        format!("http://localhost:{}{CALLBACK_PATH}/{state}", self.port)
    }

    /// `http://127.0.0.1:<port><path>` (servers that need the IP literal).
    pub fn loopback_uri(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// Waits for the one callback on [`CALLBACK_PATH`] and returns its code.
    ///
    /// # Errors
    /// See [`Self::wait_for_grant`].
    pub fn wait_for_code(
        self,
        expected_state: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<String, OAuthError> {
        self.wait_for_grant(CALLBACK_PATH, expected_state, timeout, cancel)
            .map(|grant| grant.code)
    }

    /// Waits for the one callback on `callback_path`. Consumes the listener: the port closes afterwards
    /// whatever happens.
    ///
    /// # Errors
    /// Time limit, cancellation, a wrong `state` or an error from the provider.
    pub fn wait_for_grant(
        self,
        callback_path: &str,
        expected_state: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<CodeGrant, OAuthError> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(OAuthError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(OAuthError::TimedOut);
            }
            match self.listener.accept() {
                Ok((stream, peer)) => {
                    if !peer.ip().is_loopback() {
                        continue;
                    }
                    match handle_connection(stream, callback_path, expected_state) {
                        Ok(Callback::Ignored) => continue,
                        Ok(Callback::Code(grant)) => return Ok(grant),
                        Ok(Callback::Error) => return Err(OAuthError::Denied),
                        Err(e) => return Err(e),
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    callback_path: &str,
    expected_state: &str,
) -> Result<Callback, OAuthError> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut received = Vec::new();
    let mut buf = [0u8; 2048];
    while !received.windows(4).any(|w| w == b"\r\n\r\n") && received.len() < 16 * 1024 {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => received.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&received);
    let target = text
        .lines()
        .next()
        .and_then(|line| {
            let mut parts = line.split_whitespace();
            (parts.next() == Some("GET"))
                .then(|| parts.next())
                .flatten()
        })
        .unwrap_or("");
    let result = parse_callback(target, callback_path, expected_state);
    let (status, body) = match &result {
        Ok(Callback::Ignored) => ("404 Not Found", String::new()),
        Ok(Callback::Code(_)) => ("200 OK", page_text(true)),
        _ => ("400 Bad Request", page_text(false)),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    result
}

/// The small page the browser shows after the callback.
fn page_text(ok: bool) -> String {
    let message = if ok {
        tr!(
            es: "Listo. Ya puedes cerrar esta pestaña y volver a Scrivano.",
            en: "Done. You can close this tab and go back to Scrivano."
        )
    } else {
        tr!(
            es: "No se pudo completar el inicio de sesión. Vuelve a Scrivano e inténtalo de nuevo.",
            en: "Sign-in could not be completed. Go back to Scrivano and try again."
        )
    };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Scrivano</title></head>\
         <body><p>{message}</p></body></html>"
    )
}

// ── OpenRouter ───────────────────────────────────────────────────────────────

/// OpenRouter's authorization page.
pub const OPENROUTER_AUTH_URL: &str = "https://openrouter.ai/auth";

/// The page the browser opens: `callback_url`, `code_challenge` and the `S256` method.
pub fn openrouter_auth_url(callback_url: &str, challenge: &str) -> String {
    format!(
        "{OPENROUTER_AUTH_URL}?callback_url={}&code_challenge={}&code_challenge_method=S256",
        encode_query_value(callback_url),
        encode_query_value(challenge)
    )
}

/// `POST <api_base>/auth/keys` with the code and the verifier; returns the user's key.
///
/// # Errors
/// The provider refused the code or could not be reached.
pub fn exchange_openrouter_code(
    api_base: &str,
    code: &str,
    verifier: &str,
) -> Result<String, OAuthError> {
    let agent = crate::notebook::llm::private_agent(Duration::from_secs(30));
    let url = format!("{}/auth/keys", api_base.trim_end_matches('/'));
    let body = json!({
        "code": code,
        "code_verifier": verifier,
        "code_challenge_method": "S256",
    });
    let reply: Value = match agent.post(&url).send_json(body) {
        Ok(r) => r.into_json().map_err(|_| OAuthError::Exchange(None))?,
        Err(ureq::Error::Status(code, _)) => return Err(OAuthError::Exchange(Some(code))),
        Err(ureq::Error::Transport(_)) => return Err(OAuthError::Exchange(None)),
    };
    reply
        .get("key")
        .and_then(Value::as_str)
        .filter(|k| !k.trim().is_empty())
        .map(|k| k.trim().to_string())
        .ok_or(OAuthError::Exchange(None))
}

/// The whole "Sign in with OpenRouter": listener, PKCE, browser, callback, exchange.
/// `open_browser` receives the authorization URL. Returns the new key.
///
/// # Errors
/// See [`OAuthError`].
pub fn openrouter_sign_in(
    api_base: &str,
    open_browser: &dyn Fn(&str),
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<String, OAuthError> {
    let listener = LoopbackListener::bind()?;
    let verifier = generate_verifier()?;
    let state = generate_state()?;
    let url = openrouter_auth_url(&listener.callback_url(&state), &challenge_s256(&verifier));
    open_browser(&url);
    let code = listener.wait_for_code(&state, timeout, cancel)?;
    exchange_openrouter_code(api_base, &code, &verifier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_s256_challenge_matches_the_rfc_7636_example() {
        // RFC 7636, Appendix B.
        assert_eq!(
            challenge_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn base64url_has_no_padding_and_uses_the_url_alphabet() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", &[0xfb, 0xff, 0x00]] {
            assert_eq!(base64url_decode(&base64url(bytes)).as_deref(), Some(bytes));
        }
        assert_eq!(base64url_decode("Zg==").as_deref(), Some(&b"f"[..]));
        assert_eq!(base64url_decode("Z"), None);
        assert_eq!(base64url_decode("Z*"), None);
    }

    #[test]
    fn verifiers_are_long_unreserved_and_different_each_time() {
        let a = generate_verifier().expect("random");
        let b = generate_verifier().expect("random");
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| UNRESERVED.contains(&c)));
        assert_ne!(a, b);
        assert_ne!(generate_state().expect("s"), generate_state().expect("s"));
    }

    #[test]
    fn callbacks_need_the_expected_state() {
        let code = |c: &str| {
            Ok(Callback::Code(CodeGrant {
                code: c.into(),
                client_id: None,
                scope: None,
            }))
        };
        let parse = |t: &str| parse_callback(t, CALLBACK_PATH, "abc");
        assert_eq!(parse("/callback/abc?code=x%2By"), code("x+y"));
        assert_eq!(parse("/callback?code=1&state=abc"), code("1"));
        assert_eq!(
            parse("/callback/evil?code=1"),
            Err(OAuthError::StateMismatch)
        );
        assert_eq!(parse("/callback?code=1"), Err(OAuthError::StateMismatch));
        assert_eq!(
            parse("/callback/abc?error=access_denied"),
            Ok(Callback::Error)
        );
        assert_eq!(parse("/favicon.ico"), Ok(Callback::Ignored));
        assert_eq!(parse("/callbackx/abc?code=1"), Ok(Callback::Ignored));
        assert_eq!(
            parse_callback(
                "/auth/callback?code=c&scope=openid%20email&state=abc&client_id=oaiapp_1",
                "/auth/callback",
                "abc"
            ),
            Ok(Callback::Code(CodeGrant {
                code: "c".into(),
                client_id: Some("oaiapp_1".into()),
                scope: Some("openid email".into()),
            }))
        );
        assert!(!format!("{:?}", parse("/callback/abc?code=secret")).contains("secret"));
    }

    #[test]
    fn the_auth_url_carries_the_callback_and_the_challenge() {
        let url = openrouter_auth_url("http://localhost:3000/callback/s", "ch_-");
        assert_eq!(
            url,
            "https://openrouter.ai/auth?callback_url=http%3A%2F%2Flocalhost%3A3000%2Fcallback%2Fs\
             &code_challenge=ch_-&code_challenge_method=S256"
        );
    }

    fn get(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let request = format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        stream.write_all(request.as_bytes()).expect("write");
        let mut reply = String::new();
        let _ = stream.read_to_string(&mut reply);
        reply
    }

    #[test]
    fn the_listener_is_loopback_only_and_single_use() {
        let listener = LoopbackListener::bind().expect("bind");
        let addr = listener.local_addr().expect("addr");
        assert!(addr.ip().is_loopback());
        let port = listener.port();
        assert!(listener.callback_url("st").starts_with("http://localhost:"));
        let cancel = AtomicBool::new(false);
        let client = std::thread::spawn(move || {
            let ignored = get(port, "/favicon.ico");
            let ok = get(port, "/callback/st?code=the-code");
            (ignored, ok)
        });
        let code = listener.wait_for_code("st", Duration::from_secs(10), &cancel);
        assert_eq!(code, Ok("the-code".to_string()));
        let (ignored, ok) = client.join().expect("client");
        assert!(ignored.starts_with("HTTP/1.1 404"));
        assert!(ok.starts_with("HTTP/1.1 200"));
        // Consumed: the port no longer accepts connections.
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn a_wrong_state_ends_the_wait_without_a_code() {
        let listener = LoopbackListener::bind().expect("bind");
        let port = listener.port();
        let cancel = AtomicBool::new(false);
        let client = std::thread::spawn(move || get(port, "/callback/forged?code=stolen"));
        let result = listener.wait_for_code("st", Duration::from_secs(10), &cancel);
        assert_eq!(result, Err(OAuthError::StateMismatch));
        assert!(client.join().expect("client").starts_with("HTTP/1.1 400"));
    }

    #[test]
    fn the_wait_ends_on_timeout_or_cancel() {
        let cancel = AtomicBool::new(false);
        let listener = LoopbackListener::bind().expect("bind");
        assert_eq!(
            listener.wait_for_code("s", Duration::from_millis(120), &cancel),
            Err(OAuthError::TimedOut)
        );
        cancel.store(true, Ordering::SeqCst);
        let listener = LoopbackListener::bind().expect("bind");
        assert_eq!(
            listener.wait_for_code("s", Duration::from_secs(10), &cancel),
            Err(OAuthError::Cancelled)
        );
    }

    /// Serves one canned HTTP response and returns the request it received.
    fn one_shot_server(response: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
            let mut received = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                received.extend_from_slice(&buf[..n]);
                if received.ends_with(b"}") {
                    break;
                }
            }
            let _ = stream.write_all(response.as_bytes());
            String::from_utf8_lossy(&received).into_owned()
        });
        (port, handle)
    }

    #[test]
    fn the_code_is_exchanged_for_a_key_with_the_verifier() {
        let (port, handle) = one_shot_server(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n\
             {\"key\":\"sk-or-v1-abc\",\"user_id\":\"u\"}",
        );
        let key = exchange_openrouter_code(&format!("http://127.0.0.1:{port}/api/v1"), "c", "v");
        assert_eq!(key.as_deref(), Ok("sk-or-v1-abc"));
        let seen = handle.join().expect("server");
        assert!(seen.starts_with("POST /api/v1/auth/keys"));
        assert!(seen.contains("\"code_verifier\":\"v\""));
        assert!(seen.contains("\"code_challenge_method\":\"S256\""));
    }

    #[test]
    fn a_refused_code_is_reported_with_its_status() {
        let (port, handle) = one_shot_server(
            "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nConnection: close\r\n\
             Content-Length: 2\r\n\r\n{}",
        );
        let key = exchange_openrouter_code(&format!("http://127.0.0.1:{port}/api/v1"), "c", "v");
        assert_eq!(key, Err(OAuthError::Exchange(Some(403))));
        let _ = handle.join();
    }
}
