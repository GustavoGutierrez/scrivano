//! "Sign in with ChatGPT" for open-source, locally run apps: the person's ChatGPT plan
//! (Go, Plus, Pro, Business) answers the notes instead of an API key.
//!
//! Implemented only with OpenAI's public documentation for this flow
//! (<https://developers.openai.com/siwc/token-sharing-open-source>):
//! * First sign-in registers Scrivano dynamically (`client_id=dynamic_agent_client`,
//!   `agent_name_hint=Scrivano`); the `client_id` issued to this person (`oaiapp_…`) is
//!   kept and reused. No other app's credentials, no client secret in the repository.
//! * Authorization code + PKCE (`S256`), `state` and `nonce`, redirect to
//!   `http://127.0.0.1:<port>/auth/callback` (a one-shot loopback listener).
//! * The ID token is checked (RS256 signature against OpenAI's JWKS, issuer, audience,
//!   expiry, nonce) and the `chatgpt.tokens.use.direct` scope must be granted before
//!   any request.
//! * Inference only through `POST https://api.openai.com/v1/responses` with
//!   `store: false` and `stream: true`; models from `GET /v1/models`.
//! * Tokens are refreshed before they expire, kept in the keyring (see
//!   [`crate::credentials`]) and revoked on sign-out.

use std::io::{BufRead, BufReader};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::llm::{
    json_payload, private_agent, remote_status_error, ChatRequest, ConsentGate, LlmError,
    OutboundPreview, TextGenerator,
};
use super::remote::{mark_schema_refused, schema_refused};
use crate::credentials::{Credentials, ACCOUNT_CHATGPT};
use crate::oauth::{self, base64url_decode, LoopbackListener, OAuthError};

/// Name shown to the person when Scrivano registers (`agent_name_hint`).
pub const AGENT_NAME: &str = "Scrivano";
/// `client_id` of the first, dynamic registration (never saved or used to exchange).
pub const DYNAMIC_CLIENT_ID: &str = "dynamic_agent_client";
/// Requested scopes.
pub const SCOPES: &str = "openid profile email offline_access resource.invoke \
                          chatgpt.tokens.use.direct";
/// The scope that allows using the ChatGPT plan.
pub const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
/// Callback path on the loopback listener (must not change between sign-ins).
pub const CALLBACK_PATH: &str = "/auth/callback";
/// "Manage usage": ChatGPT settings → Usage.
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";
/// Refresh this long before the access token expires.
const REFRESH_MARGIN_SECS: i64 = 120;

/// Where the flow talks to (replaced by a local server in tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub authorize: String,
    pub token: String,
    pub revoke: String,
    pub jwks: String,
    pub issuer: String,
    /// `resource` of the tokens and base of the API.
    pub api: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            authorize: "https://auth.openai.com/api/accounts/authorize".into(),
            token: "https://auth.openai.com/api/accounts/oauth/token".into(),
            revoke: "https://auth.openai.com/api/accounts/oauth/revoke".into(),
            jwks: "https://auth.openai.com/.well-known/jwks.json".into(),
            issuer: "https://auth.openai.com".into(),
            api: "https://api.openai.com/v1".into(),
        }
    }
}

/// A failed sign-in, refresh or sign-out. `Display` is shown to the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatGptError {
    OAuth(OAuthError),
    /// The callback came without the issued `client_id`, or with another one.
    Registration,
    /// The ID token did not pass the checks.
    InvalidIdToken,
    /// The token endpoint refused (status) or could not be reached (`None`).
    Token(Option<u16>),
    /// The session could not be saved.
    Storage,
}

impl From<OAuthError> for ChatGptError {
    fn from(e: OAuthError) -> Self {
        ChatGptError::OAuth(e)
    }
}

impl std::fmt::Display for ChatGptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChatGptError::OAuth(e) => e.fmt(f),
            ChatGptError::Registration => f.write_str(tr!(
                es: "ChatGPT no completó el registro de Scrivano. Vuelve a intentarlo.",
                en: "ChatGPT did not complete Scrivano's registration. Try again."
            )),
            ChatGptError::InvalidIdToken => f.write_str(tr!(
                es: "La respuesta de inicio de sesión de ChatGPT no se pudo verificar y se ha \
                 descartado.",
                en: "ChatGPT's sign-in answer could not be verified and was discarded."
            )),
            ChatGptError::Token(Some(code)) => f.write_str(&trf!(
                es: "ChatGPT rechazó el inicio de sesión (error {code}). Vuelve a iniciar sesión.",
                en: "ChatGPT refused the sign-in (error {code}). Sign in again."
            )),
            ChatGptError::Token(None) => f.write_str(tr!(
                es: "No se pudo conectar con ChatGPT. Comprueba la conexión a internet.",
                en: "Could not connect to ChatGPT. Check the internet connection."
            )),
            ChatGptError::Storage => f.write_str(tr!(
                es: "No se pudo guardar la sesión de ChatGPT en este equipo.",
                en: "The ChatGPT session could not be saved on this computer."
            )),
        }
    }
}

impl std::error::Error for ChatGptError {}

/// The signed-in ChatGPT account (stored as JSON in the keyring).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// `client_id` issued to Scrivano for this account.
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: String,
    /// Unix time (seconds) when the access token expires.
    pub expires_at: i64,
    /// Granted scopes, space-separated.
    pub scope: String,
    /// Validated `sub` of the ID token.
    pub subject: String,
    pub email: Option<String>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("client_id", &self.client_id)
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .field("tokens", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl Session {
    /// The ChatGPT plan may be used (`chatgpt.tokens.use.direct` granted).
    pub fn plan_enabled(&self) -> bool {
        has_scope(&self.scope, PLAN_SCOPE)
    }

    pub fn needs_refresh(&self, now: i64) -> bool {
        now + REFRESH_MARGIN_SECS >= self.expires_at
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

fn has_scope(scopes: &str, wanted: &str) -> bool {
    scopes.split_whitespace().any(|s| s == wanted)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A new opaque host id (`urn:uuid:<random v4>`), generated once per computer.
///
/// # Errors
/// The secure random source failed.
pub fn new_host_id() -> Result<String, OAuthError> {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| OAuthError::Random)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// What goes into the authorization URL.
pub struct AuthorizeParams<'a> {
    /// The issued `client_id` (reauthorization), or `None` for the first registration.
    pub client_id: Option<&'a str>,
    pub host_id: &'a str,
    pub redirect_uri: &'a str,
    pub state: &'a str,
    pub nonce: &'a str,
    pub challenge: &'a str,
    pub login_hint: Option<&'a str>,
}

/// The authorization URL (every value percent-encoded).
pub fn authorize_url(endpoints: &Endpoints, p: &AuthorizeParams) -> String {
    let enc = oauth::encode_query_value;
    let mut params: Vec<(&str, String)> = Vec::new();
    match p.client_id {
        Some(id) => params.push(("client_id", id.to_string())),
        None => {
            params.push(("client_id", DYNAMIC_CLIENT_ID.to_string()));
            params.push(("agent_name_hint", AGENT_NAME.to_string()));
        }
    }
    params.push(("ext_agent_host_id", p.host_id.to_string()));
    if let (Some(_), Some(hint)) = (p.client_id, p.login_hint) {
        params.push(("login_hint", hint.to_string()));
    }
    params.extend([
        ("response_type", "code".to_string()),
        ("redirect_uri", p.redirect_uri.to_string()),
        ("scope", SCOPES.to_string()),
        ("resource", endpoints.api.clone()),
        ("state", p.state.to_string()),
        ("nonce", p.nonce.to_string()),
        ("code_challenge_method", "S256".to_string()),
        ("code_challenge", p.challenge.to_string()),
    ]);
    let query: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{k}={}", enc(v)))
        .collect();
    format!("{}?{}", endpoints.authorize, query.join("&"))
}

/// The `client_id` to exchange with, from the callback and the saved one.
///
/// # Errors
/// [`ChatGptError::Registration`] when a new registration has no `client_id`, or a
/// reauthorization returns another one.
pub fn issued_client_id(
    saved: Option<&str>,
    from_callback: Option<&str>,
) -> Result<String, ChatGptError> {
    match (saved, from_callback) {
        (Some(saved), Some(got)) if saved != got => Err(ChatGptError::Registration),
        (Some(saved), _) => Ok(saved.to_string()),
        (None, Some(got)) if got != DYNAMIC_CLIENT_ID && !got.is_empty() => Ok(got.to_string()),
        (None, _) => Err(ChatGptError::Registration),
    }
}

fn form_body(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", oauth::encode_query_value(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn post_form(url: &str, pairs: &[(&str, &str)]) -> Result<Value, ChatGptError> {
    let agent = private_agent(Duration::from_secs(30));
    match agent
        .post(url)
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string(&form_body(pairs))
    {
        Ok(r) => {
            let text = r.into_string().map_err(|_| ChatGptError::Token(None))?;
            if text.trim().is_empty() {
                return Ok(Value::Null);
            }
            serde_json::from_str(&text).map_err(|_| ChatGptError::Token(None))
        }
        Err(ureq::Error::Status(code, _)) => Err(ChatGptError::Token(Some(code))),
        Err(ureq::Error::Transport(_)) => Err(ChatGptError::Token(None)),
    }
}

/// Tokens of a token endpoint reply.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenReply {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub expires_in: i64,
    pub scope: Option<String>,
}

/// Reads a token endpoint reply.
pub fn token_reply(value: &Value) -> Option<TokenReply> {
    let text = |k: &str| {
        value
            .get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(TokenReply {
        access_token: text("access_token")?,
        refresh_token: text("refresh_token"),
        id_token: text("id_token"),
        expires_in: value
            .get("expires_in")
            .and_then(Value::as_i64)
            .unwrap_or(3600),
        scope: text("scope"),
    })
}

// ── ID token ─────────────────────────────────────────────────────────────────

/// Identity from a validated ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub subject: String,
    pub email: Option<String>,
}

/// Verifies an RS256 JWS against a JWKS and returns its claims.
///
/// # Errors
/// Malformed token, unknown key, other algorithm or a bad signature.
pub fn verify_rs256(token: &str, jwks: &Value) -> Result<Value, ChatGptError> {
    let bad = || ChatGptError::InvalidIdToken;
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };
    let header: Value =
        serde_json::from_slice(&base64url_decode(h).ok_or_else(bad)?).map_err(|_| bad())?;
    if header.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err(bad());
    }
    let kid = header.get("kid").and_then(Value::as_str);
    let keys = jwks.get("keys").and_then(Value::as_array).ok_or_else(bad)?;
    let signature = base64url_decode(s).ok_or_else(bad)?;
    let message = format!("{h}.{p}");
    let verified = keys
        .iter()
        .filter(|k| k.get("kty").and_then(Value::as_str) == Some("RSA"))
        .filter(|k| kid.is_none() || k.get("kid").and_then(Value::as_str) == kid)
        .any(|k| {
            let (Some(n), Some(e)) = (
                k.get("n")
                    .and_then(Value::as_str)
                    .and_then(base64url_decode),
                k.get("e")
                    .and_then(Value::as_str)
                    .and_then(base64url_decode),
            ) else {
                return false;
            };
            RsaPublicKeyComponents { n: &n, e: &e }
                .verify(&RSA_PKCS1_2048_8192_SHA256, message.as_bytes(), &signature)
                .is_ok()
        });
    if !verified {
        return Err(bad());
    }
    serde_json::from_slice(&base64url_decode(p).ok_or_else(bad)?).map_err(|_| bad())
}

/// Checks the claims of a verified ID token.
///
/// # Errors
/// Wrong issuer, audience or nonce, expired, or without `sub`.
pub fn check_claims(
    claims: &Value,
    issuer: &str,
    client_id: &str,
    nonce: Option<&str>,
    now: i64,
) -> Result<Identity, ChatGptError> {
    let bad = Err(ChatGptError::InvalidIdToken);
    let iss = claims.get("iss").and_then(Value::as_str);
    if iss.map(|i| i.trim_end_matches('/')) != Some(issuer.trim_end_matches('/')) {
        return bad;
    }
    let audience_ok = match claims.get("aud") {
        Some(Value::String(a)) => a == client_id,
        Some(Value::Array(list)) => list.iter().any(|a| a.as_str() == Some(client_id)),
        _ => false,
    };
    if !audience_ok {
        return bad;
    }
    match claims.get("exp").and_then(Value::as_i64) {
        Some(exp) if exp > now => {}
        _ => return bad,
    }
    if let Some(nonce) = nonce {
        if claims.get("nonce").and_then(Value::as_str) != Some(nonce) {
            return bad;
        }
    }
    let Some(subject) = claims
        .get("sub")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return bad;
    };
    Ok(Identity {
        subject: subject.to_string(),
        email: claims
            .get("email")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn fetch_jwks(url: &str) -> Result<Value, ChatGptError> {
    private_agent(Duration::from_secs(15))
        .get(url)
        .call()
        .map_err(|_| ChatGptError::Token(None))?
        .into_json()
        .map_err(|_| ChatGptError::Token(None))
}

fn validate_id_token(
    endpoints: &Endpoints,
    id_token: &str,
    client_id: &str,
    nonce: Option<&str>,
) -> Result<Identity, ChatGptError> {
    let jwks = fetch_jwks(&endpoints.jwks)?;
    let claims = verify_rs256(id_token, &jwks)?;
    check_claims(&claims, &endpoints.issuer, client_id, nonce, now_secs())
}

// ── Sign in, refresh, sign out ───────────────────────────────────────────────

/// What the sign-in needs from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInRequest {
    /// `client_id` issued at an earlier registration (kept after sign-out).
    pub saved_client_id: Option<String>,
    /// Stable `ext_agent_host_id` of this computer.
    pub host_id: String,
    pub login_hint: Option<String>,
}

/// The whole sign-in. `open_browser` receives the authorization URL.
///
/// # Errors
/// See [`ChatGptError`].
pub fn sign_in(
    endpoints: &Endpoints,
    request: &SignInRequest,
    open_browser: &dyn Fn(&str),
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<Session, ChatGptError> {
    let listener = LoopbackListener::bind()?;
    let redirect_uri = listener.loopback_uri(CALLBACK_PATH);
    let verifier = oauth::generate_verifier()?;
    let state = oauth::generate_state()?;
    let nonce = oauth::generate_state()?;
    let url = authorize_url(
        endpoints,
        &AuthorizeParams {
            client_id: request.saved_client_id.as_deref(),
            host_id: &request.host_id,
            redirect_uri: &redirect_uri,
            state: &state,
            nonce: &nonce,
            challenge: &oauth::challenge_s256(&verifier),
            login_hint: request.login_hint.as_deref(),
        },
    );
    open_browser(&url);
    let grant = listener.wait_for_grant(CALLBACK_PATH, &state, timeout, cancel)?;
    let client_id = issued_client_id(
        request.saved_client_id.as_deref(),
        grant.client_id.as_deref(),
    )?;
    let reply = post_form(
        &endpoints.token,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &grant.code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect_uri),
            ("resource", &endpoints.api),
        ],
    )?;
    let tokens = token_reply(&reply).ok_or(ChatGptError::Token(None))?;
    let id_token = tokens
        .id_token
        .clone()
        .ok_or(ChatGptError::InvalidIdToken)?;
    let identity = validate_id_token(endpoints, &id_token, &client_id, Some(&nonce))?;
    Ok(Session {
        client_id,
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token.unwrap_or_default(),
        id_token,
        expires_at: now_secs() + tokens.expires_in,
        scope: tokens.scope.or(grant.scope).unwrap_or_default(),
        subject: identity.subject,
        email: identity.email,
    })
}

/// Exchanges the refresh token for new tokens (the refresh token rotates).
///
/// # Errors
/// The token endpoint refused it (sign in again) or could not be reached.
pub fn refresh(endpoints: &Endpoints, session: &Session) -> Result<Session, ChatGptError> {
    let reply = post_form(
        &endpoints.token,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &session.refresh_token),
            ("client_id", &session.client_id),
            ("resource", &endpoints.api),
        ],
    )?;
    let tokens = token_reply(&reply).ok_or(ChatGptError::Token(None))?;
    let mut next = session.clone();
    if let Some(id_token) = tokens.id_token {
        let identity = validate_id_token(endpoints, &id_token, &session.client_id, None)?;
        // Never swap the account behind the person's back.
        if identity.subject != session.subject {
            return Err(ChatGptError::InvalidIdToken);
        }
        next.id_token = id_token;
    }
    next.access_token = tokens.access_token;
    next.expires_at = now_secs() + tokens.expires_in;
    if let Some(scope) = tokens.scope {
        next.scope = scope;
    }
    if let Some(refresh_token) = tokens.refresh_token {
        next.refresh_token = refresh_token;
    }
    Ok(next)
}

/// Revokes the refresh token. `Ok` on an empty 200 (also for an already invalid one).
///
/// # Errors
/// The revocation was not confirmed (network or server failure).
pub fn revoke(endpoints: &Endpoints, session: &Session) -> Result<(), ChatGptError> {
    post_form(
        &endpoints.revoke,
        &[
            ("token", &session.refresh_token),
            ("token_type_hint", "refresh_token"),
            ("client_id", &session.client_id),
        ],
    )
    .map(|_| ())
}

// ── Models and inference ─────────────────────────────────────────────────────

/// Model ids of a `/v1/models` reply of this flow: the documented `models[].slug`
/// (without the ones whose `visibility` is not `list`), or the usual `data[].id`.
pub fn plan_models(list: &Value) -> Vec<String> {
    if let Some(models) = list.get("models").and_then(Value::as_array) {
        return models
            .iter()
            .filter(|m| {
                m.get("visibility")
                    .and_then(Value::as_str)
                    .is_none_or(|v| v == "list")
            })
            .filter_map(|m| m.get("slug").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
    }
    list.get("data")
        .and_then(Value::as_array)
        .map(|data| {
            data.iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What a model-list reply looked like, for the log (keys and counts, never values).
fn describe_models_reply(list: &Value) -> String {
    let keys: Vec<&str> = list
        .as_object()
        .map(|o| o.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let count = |key: &str| list.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    format!(
        "keys={keys:?} models={} data={}",
        count("models"),
        count("data")
    )
}

/// Models the plan offers. Sends no meeting text.
///
/// # Errors
/// The API refused the token or could not be reached.
pub fn list_models(endpoints: &Endpoints, session: &Session) -> Result<Vec<String>, LlmError> {
    let reply = private_agent(Duration::from_secs(15))
        .get(&format!("{}/models", endpoints.api))
        .set("Authorization", &format!("Bearer {}", session.access_token))
        .call();
    match reply {
        Ok(r) => {
            let list: Value = r.into_json().map_err(|_| LlmError::BadResponse)?;
            let models = plan_models(&list);
            eprintln!(
                "[chatgpt] model list: {} usable ({})",
                models.len(),
                describe_models_reply(&list)
            );
            Ok(models)
        }
        Err(ureq::Error::Status(code, _)) => Err(remote_status_error(code)),
        Err(ureq::Error::Transport(_)) => Err(LlmError::RemoteUnreachable),
    }
}

/// Body of a Responses request. `strict_schema` asks for `text.format: json_schema`;
/// otherwise the schema goes into the instructions.
pub fn responses_body(request: &ChatRequest, model: &str, strict_schema: bool) -> Value {
    let instructions = if strict_schema {
        request.system.clone()
    } else {
        format!(
            "{}\n\nReply only with a JSON object that follows this JSON schema:\n{}",
            request.system, request.schema
        )
    };
    let mut body = json!({
        "model": model,
        "instructions": instructions,
        "input": [{"role": "user", "content": request.user}],
        "store": false,
        "stream": true,
    });
    if strict_schema {
        body["text"] = json!({"format": {
            "type": "json_schema",
            "name": "respuesta",
            "strict": true,
            "schema": request.schema,
        }});
    }
    body
}

/// The error for a structured error code of this flow.
pub fn plan_error(code: &str) -> LlmError {
    match code {
        "subscription_sharing_usage_limit_exceeded" => LlmError::Blocked(trf!(
            es: "Se alcanzó el límite de uso de tu plan de ChatGPT para esta app. Puedes \
             gestionarlo en {USAGE_URL}.",
            en: "The usage limit of your ChatGPT plan for this app was reached. You can manage \
             it at {USAGE_URL}."
        )),
        "subscription_sharing_user_not_eligible" => LlmError::Blocked(
            tr!(
                es: "Tu plan de ChatGPT (o tu espacio de trabajo) no permite usarlo en otras \
                 apps. Elige otro proveedor en Ajustes → IA.",
                en: "Your ChatGPT plan (or workspace) does not allow using it in other apps. \
                 Choose another provider in Settings > AI."
            )
            .to_string(),
        ),
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            LlmError::RemoteServer(503)
        }
        "subscription_sharing_invalid_user" => LlmError::Unauthorized,
        "subscription_sharing_unsupported_capability" => LlmError::Http(400),
        "chatpass_v2_scope_not_authorized"
        | "chatpass_v2_invalid_authorization_context"
        | "subscription_sharing_route_not_supported" => LlmError::Forbidden,
        _ => LlmError::BadResponse,
    }
}

fn error_code(value: &Value) -> Option<&str> {
    value
        .get("error")
        .or_else(|| value.get("response").and_then(|r| r.get("error")))
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
}

/// Reads the text of a streamed Responses reply (server-sent events).
///
/// # Errors
/// A `response.failed` / `error` event, or a stream that ends without text.
pub fn read_stream(reader: impl BufRead) -> Result<String, LlmError> {
    let mut deltas = String::new();
    let mut done_text: Option<String> = None;
    for line in reader.lines() {
        let line = line.map_err(|_| LlmError::RemoteUnreachable)?;
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            continue;
        };
        if data == "[DONE]" {
            break;
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("response.output_text.delta") => {
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    deltas.push_str(delta);
                }
            }
            Some("response.output_text.done") => {
                done_text = event
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            Some("response.completed") => break,
            Some("response.failed" | "error") => {
                return Err(error_code(&event).map_or(LlmError::BadResponse, plan_error));
            }
            _ => {}
        }
    }
    let text = done_text.unwrap_or(deltas);
    if text.trim().is_empty() {
        return Err(LlmError::BadResponse);
    }
    Ok(text)
}

/// The ChatGPT plan as a [`TextGenerator`]. Reads the session from the credentials
/// cache, refreshes it when needed (one refresh at a time) and stores the new tokens.
pub struct ChatGptBackend {
    endpoints: Endpoints,
    credentials: Credentials,
    session: Mutex<Session>,
    gate: Arc<dyn ConsentGate>,
    agent: ureq::Agent,
}

/// The cached session, or the reason it cannot be used.
///
/// # Errors
/// Not signed in, or the plan scope was not granted.
pub fn usable_session(credentials: &Credentials) -> Result<Session, LlmError> {
    let session = credentials
        .cached(ACCOUNT_CHATGPT)
        .and_then(|s| Session::from_json(s.expose()))
        .ok_or_else(|| {
            LlmError::Blocked(
                tr!(
                    es: "Inicia sesión con ChatGPT en Ajustes → IA.",
                    en: "Sign in with ChatGPT in Settings > AI."
                )
                .to_string(),
            )
        })?;
    if !session.plan_enabled() {
        return Err(LlmError::Blocked(
            tr!(
                es: "Tu cuenta de ChatGPT no autorizó usar el plan en Scrivano. Vuelve a \
                 iniciar sesión y acepta el uso del plan, o elige otro proveedor.",
                en: "Your ChatGPT account did not authorize using the plan in Scrivano. Sign in \
                 again and accept plan usage, or choose another provider."
            )
            .to_string(),
        ));
    }
    Ok(session)
}

impl ChatGptBackend {
    /// # Errors
    /// See [`usable_session`].
    pub fn new(
        endpoints: Endpoints,
        credentials: Credentials,
        gate: Arc<dyn ConsentGate>,
    ) -> Result<Self, LlmError> {
        let session = usable_session(&credentials)?;
        Ok(Self {
            endpoints,
            credentials,
            session: Mutex::new(session),
            gate,
            agent: private_agent(Duration::from_secs(600)),
        })
    }

    /// Same backend with another time limit per request.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.agent = private_agent(timeout);
        self
    }

    fn access_token(&self) -> Result<String, LlmError> {
        let mut session = self.session.lock().map_err(|_| LlmError::BadResponse)?;
        if session.needs_refresh(now_secs()) {
            let next = refresh(&self.endpoints, &session).map_err(|e| match e {
                ChatGptError::Token(None) => LlmError::RemoteUnreachable,
                _ => LlmError::Unauthorized,
            })?;
            // Keep the rotated refresh token; losing it would sign the person out.
            let _ = self.credentials.save_now(ACCOUNT_CHATGPT, &next.to_json());
            *session = next;
        }
        Ok(session.access_token.clone())
    }

    fn post(&self, body: Value) -> Result<String, LlmError> {
        let token = self.access_token()?;
        let url = format!("{}/responses", self.endpoints.api);
        let reply = self
            .agent
            .post(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "text/event-stream")
            .send_json(body);
        match reply {
            Ok(r) => read_stream(BufReader::new(r.into_reader())),
            Err(ureq::Error::Status(code, r)) => {
                let detail: Option<Value> = r.into_json().ok();
                Err(detail
                    .as_ref()
                    .and_then(error_code)
                    .map(plan_error)
                    .filter(|e| *e != LlmError::BadResponse)
                    .unwrap_or_else(|| remote_status_error(code)))
            }
            Err(ureq::Error::Transport(_)) => Err(LlmError::RemoteUnreachable),
        }
    }
}

impl TextGenerator for ChatGptBackend {
    fn chat(&self, request: &ChatRequest) -> Result<String, LlmError> {
        let model = request.model.trim();
        if model.is_empty() {
            return Err(LlmError::Blocked(
                tr!(
                    es: "Elige el modelo de ChatGPT en Ajustes → IA.",
                    en: "Choose the ChatGPT model in Settings > AI."
                )
                .to_string(),
            ));
        }
        let preview = OutboundPreview {
            provider: "ChatGPT (api.openai.com)".to_string(),
            model: model.to_string(),
            text: format!("{}\n\n{}", request.system, request.user),
        };
        if !self.gate.approve(&preview) {
            return Err(LlmError::Declined);
        }
        let refusal_key = format!("{}/responses|{model}", self.endpoints.api);
        if !schema_refused(&refusal_key) {
            match self.post(responses_body(request, model, true)) {
                Err(LlmError::Http(400)) => mark_schema_refused(&refusal_key),
                Ok(text) => return Ok(json_payload(&text).to_string()),
                Err(e) => return Err(e),
            }
        }
        let text = self.post(responses_body(request, model, false))?;
        Ok(json_payload(&text).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notebook::llm::DenyAll;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // RFC 7515, Appendix A.2: a published RSA test key (not a secret).
    const N: &str = "ofgWCuLjybRlzo0tZWJjNiuSfb4p4fAkd_wWJcyQoTbji9k0l8W26mPddxHmfHQp-Vaw-4qPCJrcS2mJPMEzP1Pt0Bm4d4QlL-yRT-SFd2lZS-pCgNMsD1W_YpRPEwOWvG6b32690r2jZ47soMZo9wGzjb_7OMg0LOL-bSf63kpaSHSXndS5z5rexMdbBYUsLA9e-KXBdQOS-UTo7WTBEMa2R2CapHg665xsmtdVMTBQY4uDZlxvb3qCo5ZwKh9kG4LT6_I5IhlJH7aGhyxXFvUK-DWNmoudF8NAco9_h9iaGNj8q2ethFkMLs91kzk2PAcDTW9gb54h4FRWyuXpoQ";
    const D: &str = "Eq5xpGnNCivDflJsRQBXHx1hdR1k6Ulwe2JZD50LpXyWPEAeP88vLNO97IjlA7_GQ5sLKMgvfTeXZx9SE-7YwVol2NXOoAJe46sui395IW_GO-pWJ1O0BkTGoVEn2bKVRUCgu-GjBVaYLU6f3l9kJfFNS3E0QbVdxzubSu3Mkqzjkn439X0M_V51gfpRLI9JYanrC4D4qAdGcopV_0ZHHzQlBjudU2QvXt4ehNYTCBr6XCLQUShb1juUO1ZdiYoFaFQT5Tw8bGUl_x_jTj3ccPDVZFD9pIuhLhBOneufuBiB4cS98l2SR_RQyGWSeWjnczT0QU91p1DhOVRuOopznQ";
    const P: &str = "4BzEEOtIpmVdVEZNCqS7baC4crd0pqnRH_5IB3jw3bcxGn6QLvnEtfdUdiYrqBdss1l58BQ3KhooKeQTa9AB0Hw_Py5PJdTJNPY8cQn7ouZ2KKDcmnPGBY5t7yLc1QlQ5xHdwW1VhvKn-nXqhJTBgIPgtldC-KDV5z-y2XDwGUc";
    const Q: &str = "uQPEfgmVtjL0Uyyx88GZFF1fOunH3-7cepKmtH4pxhtCoHqpWmT8YAmZxaewHgHAjLYsp1ZSe7zFYHj7C6ul7TjeLQeZD_YwD66t62wDmpe_HlB-TnBA-njbglfIsRLtXlnDzQkv5dTltRJ11BKBBypeeF6689rjcJIDEz9RWdc";
    const DP: &str = "BwKfV3Akq5_MFZDFZCnW-wzl-CCo83WoZvnLQwCTeDv8uzluRSnm71I3QCLdhrqE2e9YkxvuxdBfpT_PI7Yz-FOKnu1R6HsJeDCjn12Sk3vmAktV2zb34MCdy7cpdTh_YVr7tss2u6vneTwrA86rZtu5Mbr1C1XsmvkxHQAdYo0";
    const DQ: &str = "h_96-mK1R_7glhsum81dZxjTnYynPbZpHziZjeeHcXYsXaaMwkOlODsWa7I9xXDoRwbKgB719rrmI2oKr6N3Do9U0ajaHF-NKJnwgjMd2w9cjz3_-kyNlxAr2v4IKhGNpmM5iIgOS1VZnOZ68m6_pbLBSp3nssTdlqvd0tIiTHU";
    const QI: &str = "IYd7DHOhrWvxkwPQsRM2tOgrjbcrfvtQJipd-DlcxyVuuM9sQLdgjVk2oy26F0EmpScGLq2MowX7fhd_QJQ3ydy5cY7YIBi87w93IKLEdfnbJtoOPLUW0ITrJReOgo1cq9SbsxYawBgfp_gh6A5603k2-ZQwVK0JKSHuLFkuQ3U";
    /// The RFC's own signed example.
    const RFC_JWS: &str = "eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqvhJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw";

    fn jwks() -> Value {
        json!({"keys": [{"kty": "RSA", "kid": "k1", "n": N, "e": "AQAB"}]})
    }

    fn sign(header: &Value, claims: &Value) -> String {
        let b = |s: &str| base64url_decode(s).expect("b64");
        let (n, e, d, p, q, dp, dq, qi) = (b(N), b("AQAB"), b(D), b(P), b(Q), b(DP), b(DQ), b(QI));
        let key = ring::rsa::KeyPairComponents {
            public_key: ring::rsa::PublicKeyComponents {
                n: n.as_slice(),
                e: e.as_slice(),
            },
            d: d.as_slice(),
            p: p.as_slice(),
            q: q.as_slice(),
            dP: dp.as_slice(),
            dQ: dq.as_slice(),
            qInv: qi.as_slice(),
        };
        let pair = ring::rsa::KeyPair::from_components(&key).expect("key");
        let input = format!(
            "{}.{}",
            oauth::base64url(header.to_string().as_bytes()),
            oauth::base64url(claims.to_string().as_bytes())
        );
        let mut sig = vec![0u8; pair.public().modulus_len()];
        pair.sign(
            &ring::signature::RSA_PKCS1_SHA256,
            &ring::rand::SystemRandom::new(),
            input.as_bytes(),
            &mut sig,
        )
        .expect("sign");
        format!("{input}.{}", oauth::base64url(&sig))
    }

    #[test]
    fn the_rfc_7515_example_signature_verifies() {
        let claims = verify_rs256(RFC_JWS, &jwks()).expect("valid");
        assert_eq!(claims["iss"], "joe");
        // One flipped character in the signature is refused.
        let tampered = RFC_JWS.replacen("cC4h", "cC4i", 1);
        assert_eq!(
            verify_rs256(&tampered, &jwks()),
            Err(ChatGptError::InvalidIdToken)
        );
    }

    #[test]
    fn id_tokens_need_the_right_issuer_audience_nonce_and_time() {
        let claims = json!({
            "iss": "https://auth.openai.com", "aud": ["oaiapp_1"], "sub": "user-1",
            "email": "a@example.com", "nonce": "n1", "exp": 2_000,
        });
        let token = sign(&json!({"alg": "RS256", "kid": "k1"}), &claims);
        let verified = verify_rs256(&token, &jwks()).expect("signature");
        let ok = check_claims(
            &verified,
            "https://auth.openai.com",
            "oaiapp_1",
            Some("n1"),
            1_000,
        );
        assert_eq!(
            ok,
            Ok(Identity {
                subject: "user-1".into(),
                email: Some("a@example.com".into())
            })
        );
        let fail = |iss: &str, aud: &str, nonce: Option<&str>, now: i64| {
            check_claims(&verified, iss, aud, nonce, now)
        };
        let invalid = Err(ChatGptError::InvalidIdToken);
        assert_eq!(fail("https://evil", "oaiapp_1", Some("n1"), 1_000), invalid);
        assert_eq!(
            fail("https://auth.openai.com", "other", Some("n1"), 1_000),
            invalid
        );
        assert_eq!(
            fail("https://auth.openai.com", "oaiapp_1", Some("n2"), 1_000),
            invalid
        );
        assert_eq!(
            fail("https://auth.openai.com", "oaiapp_1", Some("n1"), 3_000),
            invalid
        );
        // Other algorithms and unknown keys are refused.
        let none = sign(&json!({"alg": "HS256", "kid": "k1"}), &claims);
        assert_eq!(
            verify_rs256(&none, &jwks()),
            Err(ChatGptError::InvalidIdToken)
        );
        let unknown = sign(&json!({"alg": "RS256", "kid": "k2"}), &claims);
        assert_eq!(
            verify_rs256(&unknown, &jwks()),
            Err(ChatGptError::InvalidIdToken)
        );
    }

    #[test]
    fn the_authorize_url_registers_dynamically_then_reuses_the_issued_client() {
        let endpoints = Endpoints::default();
        let params = AuthorizeParams {
            client_id: None,
            host_id: "urn:uuid:1",
            redirect_uri: "http://127.0.0.1:1455/auth/callback",
            state: "s",
            nonce: "n",
            challenge: "c",
            login_hint: Some("a@example.com"),
        };
        let first = authorize_url(&endpoints, &params);
        assert!(first.starts_with("https://auth.openai.com/api/accounts/authorize?"));
        assert!(first.contains("client_id=dynamic_agent_client"));
        assert!(first.contains("agent_name_hint=Scrivano"));
        assert!(first.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback"));
        assert!(first.contains("scope=openid%20profile%20email%20offline_access%20resource.invoke%20chatgpt.tokens.use.direct"));
        assert!(first.contains("resource=https%3A%2F%2Fapi.openai.com%2Fv1"));
        assert!(first.contains("code_challenge_method=S256"));
        assert!(first.contains("ext_agent_host_id=urn%3Auuid%3A1"));
        assert!(!first.contains("login_hint"));
        let again = authorize_url(
            &endpoints,
            &AuthorizeParams {
                client_id: Some("oaiapp_1"),
                ..params
            },
        );
        assert!(again.contains("client_id=oaiapp_1"));
        assert!(!again.contains("agent_name_hint"));
        assert!(again.contains("login_hint=a%40example.com"));
    }

    #[test]
    fn issued_client_ids_are_required_and_must_not_change() {
        assert_eq!(
            issued_client_id(None, Some("oaiapp_1")),
            Ok("oaiapp_1".into())
        );
        assert_eq!(
            issued_client_id(None, None),
            Err(ChatGptError::Registration)
        );
        assert_eq!(
            issued_client_id(None, Some(DYNAMIC_CLIENT_ID)),
            Err(ChatGptError::Registration)
        );
        assert_eq!(
            issued_client_id(Some("oaiapp_1"), None),
            Ok("oaiapp_1".into())
        );
        assert_eq!(
            issued_client_id(Some("oaiapp_1"), Some("oaiapp_2")),
            Err(ChatGptError::Registration)
        );
    }

    #[test]
    fn host_ids_are_uuid_urns() {
        let id = new_host_id().expect("random");
        assert!(id.starts_with("urn:uuid:"));
        assert_eq!(id.len(), "urn:uuid:".len() + 36);
        assert_eq!(&id[9 + 14..9 + 15], "4");
        assert_ne!(id, new_host_id().expect("random"));
    }

    fn session() -> Session {
        Session {
            client_id: "oaiapp_1".into(),
            access_token: "at".into(),
            refresh_token: "rt".into(),
            id_token: "it".into(),
            expires_at: now_secs() + 3600,
            scope: SCOPES.into(),
            subject: "user-1".into(),
            email: None,
        }
    }

    #[test]
    fn sessions_hide_tokens_and_know_their_plan_scope_and_expiry() {
        let s = session();
        assert!(!format!("{s:?}").contains("\"at\""));
        assert!(s.plan_enabled());
        assert!(!s.needs_refresh(now_secs()));
        assert!(s.needs_refresh(s.expires_at - 10));
        assert_eq!(Session::from_json(&s.to_json()), Some(s.clone()));
        let without = Session {
            scope: "openid email".into(),
            ..s
        };
        assert!(!without.plan_enabled());
        let creds = Credentials::in_memory();
        creds
            .save_now(ACCOUNT_CHATGPT, &without.to_json())
            .expect("save");
        assert!(matches!(usable_session(&creds), Err(LlmError::Blocked(_))));
        assert!(matches!(
            usable_session(&Credentials::in_memory()),
            Err(LlmError::Blocked(_))
        ));
    }

    #[test]
    fn requests_follow_the_documented_limits() {
        let request = ChatRequest {
            model: "m".into(),
            system: "sys".into(),
            user: "texto".into(),
            schema: json!({"type": "object"}),
            num_ctx: None,
        };
        let body = responses_body(&request, "gpt-x", true);
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert_eq!(body["instructions"], "sys");
        assert_eq!(body["input"][0]["role"], "user");
        assert_eq!(body["text"]["format"]["type"], "json_schema");
        assert!(body.get("temperature").is_none());
        assert!(body.get("max_output_tokens").is_none());
        let plain = responses_body(&request, "gpt-x", false);
        assert!(plain.get("text").is_none());
        assert!(plain["instructions"]
            .as_str()
            .unwrap_or("")
            .contains("JSON schema"));
    }

    #[test]
    fn streams_are_read_and_failures_mapped() {
        let stream = "event: response.output_text.delta\n\
            data: {\"type\":\"response.output_text.delta\",\"delta\":\"{\\\"a\\\":\"}\n\n\
            data: {\"type\":\"response.output_text.delta\",\"delta\":\"1}\"}\n\n\
            data: {\"type\":\"response.completed\",\"response\":{}}\n\n";
        assert_eq!(read_stream(stream.as_bytes()).as_deref(), Ok("{\"a\":1}"));
        let failed = "data: {\"type\":\"response.failed\",\"response\":{\"error\":\
            {\"code\":\"subscription_sharing_usage_limit_exceeded\"}}}\n\n";
        let error = read_stream(failed.as_bytes()).expect_err("limit");
        assert!(error.to_string().contains(USAGE_URL));
        assert_eq!(read_stream("".as_bytes()), Err(LlmError::BadResponse));
        assert_eq!(
            plan_error("subscription_sharing_invalid_user"),
            LlmError::Unauthorized
        );
    }

    #[test]
    fn model_lists_keep_only_listed_slugs() {
        let list = json!({"models": [
            {"slug": "gpt-5", "display_name": "GPT-5", "visibility": "list"},
            {"slug": "hidden", "visibility": "hide"},
        ]});
        assert_eq!(plan_models(&list), ["gpt-5"]);
        assert!(plan_models(&json!({})).is_empty());
    }

    #[test]
    fn model_lists_without_visibility_or_in_the_standard_shape_are_kept() {
        // Entries without `visibility` are meant to be shown.
        let list =
            json!({"models": [{"slug": "gpt-6.2-sol"}, {"slug": "x", "visibility": "hide"}]});
        assert_eq!(plan_models(&list), ["gpt-6.2-sol"]);
        // The usual `/v1/models` shape (`data[].id`).
        let standard =
            json!({"object": "list", "data": [{"id": "gpt-6.1-sol"}, {"id": "gpt-6.2-sol"}]});
        assert_eq!(plan_models(&standard), ["gpt-6.1-sol", "gpt-6.2-sol"]);
    }

    /// Serves canned responses, one per connection, and returns what was received.
    fn server(responses: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                let mut received = Vec::new();
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    received.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&received);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if received.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let _ = stream.write_all(response.as_bytes());
                seen.push(String::from_utf8_lossy(&received).into_owned());
            }
            seen
        });
        (port, handle)
    }

    fn endpoints(port: u16) -> Endpoints {
        let base = format!("http://127.0.0.1:{port}");
        Endpoints {
            authorize: format!("{base}/authorize"),
            token: format!("{base}/token"),
            revoke: format!("{base}/revoke"),
            jwks: format!("{base}/jwks"),
            issuer: "https://auth.openai.com".into(),
            api: format!("{base}/v1"),
        }
    }

    fn http(status: &str, content_type: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn refresh_rotates_the_refresh_token_with_a_form_post() {
        let (port, handle) = server(vec![http(
            "200 OK",
            "application/json",
            "{\"access_token\":\"at2\",\"refresh_token\":\"rt2\",\"expires_in\":3600,\
             \"scope\":\"openid chatgpt.tokens.use.direct\"}",
        )]);
        let next = refresh(&endpoints(port), &session()).expect("refreshed");
        assert_eq!(next.access_token, "at2");
        assert_eq!(next.refresh_token, "rt2");
        assert!(next.plan_enabled());
        let seen = handle.join().expect("server");
        assert!(seen[0].starts_with("POST /token"));
        assert!(seen[0].contains("application/x-www-form-urlencoded"));
        assert!(seen[0].contains("grant_type=refresh_token"));
        assert!(seen[0].contains("client_id=oaiapp_1"));
        assert!(seen[0].contains("resource=http"));
    }

    #[test]
    fn revocation_needs_a_200_answer() {
        let (port, handle) = server(vec![
            http("200 OK", "application/json", ""),
            http("503 Service Unavailable", "application/json", "{}"),
        ]);
        assert_eq!(revoke(&endpoints(port), &session()), Ok(()));
        assert_eq!(
            revoke(&endpoints(port), &session()),
            Err(ChatGptError::Token(Some(503)))
        );
        let seen = handle.join().expect("server");
        assert!(seen[0].contains("token_type_hint=refresh_token"));
    }

    #[test]
    fn a_chat_streams_from_the_responses_endpoint_after_consent() {
        let sse =
            "data: {\"type\":\"response.output_text.done\",\"text\":\"{\\\"ok\\\":true}\"}\n\n\
                   data: {\"type\":\"response.completed\"}\n\n";
        let (port, handle) = server(vec![
            http(
                "400 Bad Request",
                "application/json",
                "{\"error\":{\"code\":\"subscription_sharing_unsupported_capability\",\
                 \"param\":\"text.format\"}}",
            ),
            http("200 OK", "text/event-stream", sse),
        ]);
        let creds = Credentials::in_memory();
        creds
            .save_now(ACCOUNT_CHATGPT, &session().to_json())
            .expect("save");
        struct Yes;
        impl ConsentGate for Yes {
            fn approve(&self, _: &OutboundPreview) -> bool {
                true
            }
        }
        let backend =
            ChatGptBackend::new(endpoints(port), creds.clone(), Arc::new(Yes)).expect("backend");
        let request = ChatRequest {
            model: "gpt-x".into(),
            system: "s".into(),
            user: "u".into(),
            schema: json!({"type": "object"}),
            num_ctx: None,
        };
        assert_eq!(backend.chat(&request).as_deref(), Ok("{\"ok\":true}"));
        let seen = handle.join().expect("server");
        assert!(seen[0].starts_with("POST /v1/responses"));
        assert!(seen[0].contains("Bearer at"));
        assert!(seen[0].contains("\"store\":false"));
        assert!(seen[0].contains("json_schema"));
        assert!(!seen[1].contains("json_schema"));
        // Declined: nothing is sent.
        let denied = ChatGptBackend::new(endpoints(port), creds, Arc::new(DenyAll)).expect("b");
        assert_eq!(denied.chat(&request), Err(LlmError::Declined));
    }
}
