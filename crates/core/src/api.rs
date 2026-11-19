//! api.beeper.com client: the email-code login flow and /whoami.
//!
//! The bearer token below is Beeper's public "third-party client" marker; it is
//! not a user secret (same value shipped by gomuks and bbctl).

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;

use crate::bridges::BridgeStateContent;

pub const BEEPER_PUBLIC_API_TOKEN: &str = "BEEPER-PRIVATE-API-PLEASE-DONT-USE";
/// Wire identifier sent to Beeper's login API. This must stay `beeper-lite`:
/// it is what the server has always seen from this client, and changing it can
/// break login. It is not the product name any more.
pub const APP_TYPE: &str = "beeper-lite";

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Beeper rejected the code ({retries})")]
    CodeRejected { retries: String },
    #[error("Beeper API HTTP {status}: {message}")]
    Status { status: u16, message: String },
    #[error("unexpected response from Beeper: {0}")]
    Unexpected(String),
    #[error(transparent)]
    Request(#[from] reqwest::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Clone)]
pub struct BeeperApi {
    http: reqwest::Client,
    base: String,
}

impl std::fmt::Debug for BeeperApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BeeperApi")
            .field("base", &self.base)
            .finish()
    }
}

impl BeeperApi {
    pub fn new(api_base: impl Into<String>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(format!("booplet/{}", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            base: api_base.into(),
        })
    }

    /// Step 1: create a login request.
    pub async fn start_login(&self) -> Result<String, ApiError> {
        let resp = self
            .http
            .post(format!("{}/user/login", self.base))
            .bearer_auth(BEEPER_PUBLIC_API_TOKEN)
            .json(&serde_json::json!({}))
            .send()
            .await?;
        let value = parse_json(resp).await?;
        value
            .get("request")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| ApiError::Unexpected(format!("no request id in {value}")))
    }

    /// Step 2: ask Beeper to email a 6-digit code.
    pub async fn request_email(&self, request: &str, email: &str) -> Result<(), ApiError> {
        let resp = self
            .http
            .post(format!("{}/user/login/email", self.base))
            .bearer_auth(BEEPER_PUBLIC_API_TOKEN)
            .json(&serde_json::json!({
                "request": request,
                "email": email,
                "appType": APP_TYPE,
                "onlyExistingAccounts": true,
            }))
            .send()
            .await?;
        // gomuks and bbctl never decode this response body: Beeper answers
        // 200/204 with an empty body, so any 2xx means the code was sent.
        expect_ok(resp).await
    }

    /// Step 3: exchange the emailed code for a JWT. On a bad code Beeper returns
    /// HTTP 403 with `retries`; surface that instead of a generic failure.
    pub async fn submit_code(&self, request: &str, code: &str) -> Result<LoginToken, ApiError> {
        let resp = self
            .http
            .post(format!("{}/user/login/response", self.base))
            .bearer_auth(BEEPER_PUBLIC_API_TOKEN)
            .json(&serde_json::json!({
                "request": request,
                "response": code,
                "appType": APP_TYPE,
                "onlyExistingAccounts": true,
            }))
            .send()
            .await?;

        let (status, text) = read_body(resp).await?;
        if !(200..300).contains(&status) {
            // A wrong code is HTTP 403 with `retries`; surface that instead of
            // a generic failure. The count may be missing (or the body may not
            // be JSON at all) — say "unknown" rather than failing to decode.
            if status == 403 {
                let retries = serde_json::from_str::<Value>(text.trim())
                    .ok()
                    .and_then(|value| value.get("retries").map(|v| v.to_string()))
                    .unwrap_or_else(|| "unknown".into());
                return Err(ApiError::CodeRejected { retries });
            }
            return Err(ApiError::Status {
                status,
                message: error_body(&text),
            });
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(ApiError::Unexpected("login response body is empty".into()));
        }
        let value: Value = serde_json::from_str(trimmed).map_err(|e| {
            ApiError::Unexpected(format!(
                "login response is not JSON ({e}): {}",
                truncate_body(trimmed)
            ))
        })?;
        let token = value
            .get("token")
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::Unexpected("login response has no token".into()))?
            .to_owned();
        Ok(LoginToken {
            jwt: token,
            raw: value,
        })
    }

    /// `GET /whoami` — raw server-side view (diagnostics only; never print the
    /// token). Includes userInfo.hungryUrl / useHungryserv.
    pub async fn whoami_raw(&self, access_token: &str) -> Result<Value, ApiError> {
        let resp = self
            .http
            .get(format!("{}/whoami", self.base))
            .bearer_auth(access_token)
            .send()
            .await?;
        parse_json(resp).await
    }

    /// `GET /whoami` — server-side view of bridges. Used only as a fallback when
    /// `com.beeper.bridge_state` account data has not arrived.
    pub async fn whoami(&self, access_token: &str) -> Result<Option<BridgeStateContent>, ApiError> {
        let value = self.whoami_raw(access_token).await?;
        let bridges = value
            .get("user")
            .and_then(|u| u.get("bridges"))
            .cloned()
            .unwrap_or_else(|| Value::Object(Default::default()));
        Ok(
            serde_json::from_value::<BridgeStateContent>(serde_json::json!({
                "bridges": bridges
            }))
            .ok(),
        )
    }
}

/// Login response payload. Deliberately not Debug-printable.
pub struct LoginToken {
    pub jwt: String,
    pub raw: Value,
}

impl std::fmt::Debug for LoginToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginToken").finish_non_exhaustive()
    }
}

impl LoginToken {
    pub fn whoami_profile(&self) -> BTreeMap<String, Value> {
        self.raw
            .get("whoami")
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default()
    }

    /// The email/user id in the whoami payload, if present (for display only).
    pub fn account_label(&self) -> Option<String> {
        let who = self.raw.get("whoami")?;
        for key in ["username", "email", "fullName", "userID"] {
            if let Some(s) = who.get(key).and_then(Value::as_str)
                && !s.is_empty()
            {
                return Some(s.to_owned());
            }
        }
        None
    }
}

#[derive(Debug, Deserialize)]
pub struct MatrixLoginResponse {
    pub access_token: String,
    pub user_id: String,
    pub device_id: String,
}

/// Step 4: exchange the Beeper JWT for a Matrix access token.
pub async fn matrix_login(
    homeserver: &str,
    jwt: &str,
    device_id: &str,
    display_name: &str,
) -> Result<MatrixLoginResponse> {
    let http = reqwest::Client::builder()
        .user_agent(format!("booplet/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()?;
    let resp = http
        .post(format!("{homeserver}/_matrix/client/v3/login"))
        .json(&serde_json::json!({
            "type": "org.matrix.login.jwt",
            "token": jwt,
            "device_id": device_id,
            "initial_device_display_name": display_name,
        }))
        .send()
        .await?;
    let (status, text) = read_body(resp).await?;
    if !(200..300).contains(&status) {
        anyhow::bail!(
            "Matrix JWT login failed (HTTP {}): {}",
            status,
            error_body(&text)
        );
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        anyhow::bail!("Matrix JWT login returned an empty body");
    }
    let value: Value = serde_json::from_str(trimmed).map_err(|e| {
        anyhow::anyhow!(
            "Matrix JWT login returned a non-JSON body ({e}): {}",
            truncate_body(trimmed)
        )
    })?;
    Ok(serde_json::from_value(value)?)
}

/// Read-only reachability probe for the unauthenticated matrix endpoints.
pub struct ProbeResult {
    pub homeserver: String,
    pub versions_ok: bool,
    pub versions_detail: String,
    pub jwt_flow: bool,
    pub api_base: String,
    pub api_reachable: bool,
    pub api_detail: String,
}

pub async fn probe(homeserver: &str, api_base: &str) -> Result<ProbeResult> {
    let http = reqwest::Client::builder()
        .user_agent(format!("booplet/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()?;

    let versions = http
        .get(format!("{homeserver}/_matrix/client/versions"))
        .send()
        .await;
    let (versions_ok, versions_detail) = match versions {
        Ok(resp) if resp.status().is_success() => {
            let value: Value = resp.json().await.unwrap_or(Value::Null);
            let versions = value
                .get("versions")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            let sss = value
                .get("unstable_features")
                .and_then(|f| f.get("org.matrix.simplified_msc3575"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            (
                true,
                format!("{versions} spec versions, simplified_msc3575={sss}"),
            )
        }
        Ok(resp) => (false, format!("HTTP {}", resp.status())),
        Err(e) => (false, e.to_string()),
    };

    let jwt_flow = match http
        .get(format!("{homeserver}/_matrix/client/v3/login"))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let value: Value = resp.json().await.unwrap_or(Value::Null);
            value
                .get("flows")
                .and_then(Value::as_array)
                .map(|flows| {
                    flows.iter().any(|f| {
                        f.get("type").and_then(Value::as_str) == Some("org.matrix.login.jwt")
                    })
                })
                .unwrap_or(false)
        }
        _ => false,
    };

    // Unauthenticated /whoami should be 401: proves api.beeper.com is reachable.
    let api = http.get(format!("{api_base}/whoami")).send().await;
    let (api_reachable, api_detail) = match api {
        Ok(resp) => {
            let status = resp.status().as_u16();
            (
                true,
                format!("HTTP {status} (401 expected without a token)"),
            )
        }
        Err(e) => (false, e.to_string()),
    };

    Ok(ProbeResult {
        homeserver: homeserver.to_owned(),
        versions_ok,
        versions_detail,
        jwt_flow,
        api_base: api_base.to_owned(),
        api_reachable,
        api_detail,
    })
}

/// Read a response body as text. An empty body is legal and yields `""`.
async fn read_body(resp: reqwest::Response) -> Result<(u16, String), ApiError> {
    let status = resp.status().as_u16();
    let text = resp.text().await?;
    Ok((status, text))
}

/// Read a JSON response body, tolerating empty bodies: a 2xx with no body
/// parses to `Value::Null` instead of failing with a decoder EOF error (the
/// Beeper API answers `POST /user/login/email` with 200/204 and no body).
/// Non-2xx responses become [`ApiError::Status`] carrying the status plus the
/// truncated response body.
/// Read-only probes against one Matrix base URL (used by diagnostics to compare
/// the roomserv front door with the per-user hungryserv URL).
#[derive(Debug, Clone, Default)]
pub struct MatrixHttpProbe {
    pub base: String,
    pub versions_status: Option<u16>,
    pub simplified_sliding_sync: bool,
    pub joined_rooms: Option<usize>,
    pub joined_rooms_error: Option<String>,
    pub sss_status: Option<u16>,
    pub sss_room_count: Option<u64>,
    pub sss_error: Option<String>,
    pub classic_join: Option<usize>,
    pub classic_invite: Option<usize>,
    pub classic_leave: Option<usize>,
    pub classic_bridge_state: bool,
    pub classic_error: Option<String>,
}

pub async fn matrix_http_probe(base: &str, access_token: &str) -> Result<MatrixHttpProbe> {
    let base = base.trim_end_matches('/');
    let http = reqwest::Client::builder()
        .user_agent(format!("booplet/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()?;
    let mut out = MatrixHttpProbe {
        base: base.to_owned(),
        ..Default::default()
    };

    if let Ok(resp) = http
        .get(format!("{base}/_matrix/client/versions"))
        .send()
        .await
    {
        out.versions_status = Some(resp.status().as_u16());
        if let Ok(value) = resp.json::<Value>().await {
            out.simplified_sliding_sync = value
                .get("unstable_features")
                .and_then(|f| f.get("org.matrix.simplified_msc3575"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
        }
    }

    match http
        .get(format!("{base}/_matrix/client/v3/joined_rooms"))
        .bearer_auth(access_token)
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if status.is_success() {
                match serde_json::from_str::<Value>(&body) {
                    Ok(value) => {
                        out.joined_rooms = value
                            .get("joined_rooms")
                            .and_then(Value::as_array)
                            .map(|a| a.len());
                    }
                    Err(e) => out.joined_rooms_error = Some(format!("bad JSON: {e}")),
                }
            } else {
                out.joined_rooms_error = Some(format!("HTTP {}: {}", status.as_u16(), clip(&body)));
            }
        }
        Err(e) => out.joined_rooms_error = Some(e.to_string()),
    }

    let body = serde_json::json!({
        "lists": {
            "probe": {
                "ranges": [[0, 20]],
                "required_state": [["m.room.name", ""]],
                "timeline_limit": 0
            }
        }
    });
    match http
        .post(format!(
            "{base}/_matrix/client/unstable/org.matrix.simplified_msc3575/sync"
        ))
        .bearer_auth(access_token)
        .json(&body)
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            out.sss_status = Some(status.as_u16());
            if status.is_success() {
                if let Ok(value) = serde_json::from_str::<Value>(&body) {
                    out.sss_room_count = value
                        .get("lists")
                        .and_then(|l| l.get("probe"))
                        .and_then(|p| p.get("count"))
                        .and_then(Value::as_u64);
                } else {
                    out.sss_error = Some("bad JSON".into());
                }
            } else {
                out.sss_error = Some(format!("HTTP {}: {}", status.as_u16(), clip(&body)));
            }
        }
        Err(e) => out.sss_error = Some(e.to_string()),
    }

    Ok(out)
}

/// Classic `/sync` probe (read-only): total rooms per membership and whether
/// `com.beeper.bridge_state` is present. Timelines and presence are filtered
/// out so the response stays small.
pub async fn classic_sync_probe(base: &str, access_token: &str) -> Result<MatrixHttpProbe> {
    let base = base.trim_end_matches('/');
    let http = reqwest::Client::builder()
        .user_agent(format!("booplet/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()?;
    let mut out = MatrixHttpProbe {
        base: base.to_owned(),
        ..Default::default()
    };
    let filter = serde_json::json!({
        "presence": {"types": []},
        "room": {
            "timeline": {"limit": 1},
            "state": {"lazy_load_members": true},
            "ephemeral": {"types": []},
            "account_data": {"types": ["m.tag", "com.beeper.inbox.done", "m.marked_unread", "com.beeper.mute", "com.beeper.exclude_from_timeline"]}
        }
    })
    .to_string();
    let mut url = reqwest::Url::parse(&format!("{base}/_matrix/client/v3/sync"))?;
    url.query_pairs_mut()
        .append_pair("timeout", "0")
        .append_pair("filter", &filter);
    match http.get(url).bearer_auth(access_token).send().await {
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                out.classic_error = Some(format!("HTTP {}: {}", status.as_u16(), clip(&body)));
                return Ok(out);
            }
            match serde_json::from_str::<Value>(&body) {
                Ok(value) => {
                    let count = |key: &str| {
                        value
                            .get("rooms")
                            .and_then(|r| r.get(key))
                            .and_then(Value::as_object)
                            .map(|m| m.len())
                    };
                    out.classic_join = count("join");
                    out.classic_invite = count("invite");
                    out.classic_leave = count("leave");
                    out.classic_bridge_state = value
                        .get("account_data")
                        .and_then(|a| a.get("events"))
                        .and_then(Value::as_array)
                        .is_some_and(|events| {
                            events.iter().any(|e| {
                                e.get("type").and_then(Value::as_str)
                                    == Some("com.beeper.bridge_state")
                            })
                        });
                }
                Err(e) => out.classic_error = Some(format!("bad JSON: {e}")),
            }
        }
        Err(e) => out.classic_error = Some(e.to_string()),
    }
    Ok(out)
}

fn clip(s: &str) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(300).collect()
}

async fn parse_json(resp: reqwest::Response) -> Result<Value, ApiError> {
    let (status, text) = read_body(resp).await?;
    let trimmed = text.trim();
    if (200..300).contains(&status) {
        if trimmed.is_empty() {
            return Ok(Value::Null);
        }
        return serde_json::from_str(trimmed).map_err(|e| {
            ApiError::Unexpected(format!(
                "HTTP {status} body is not JSON ({e}): {}",
                truncate_body(trimmed)
            ))
        });
    }
    Err(ApiError::Status {
        status,
        message: error_body(&text),
    })
}

/// Succeed on any 2xx regardless of the body (including 204 / an empty body),
/// the way gomuks and bbctl treat `POST /user/login/email`. Non-2xx responses
/// become [`ApiError::Status`] with the status plus the truncated body.
async fn expect_ok(resp: reqwest::Response) -> Result<(), ApiError> {
    let (status, text) = read_body(resp).await?;
    if (200..300).contains(&status) {
        return Ok(());
    }
    Err(ApiError::Status {
        status,
        message: error_body(&text),
    })
}

/// Error message for a non-2xx body: the JSON `error` field when present,
/// otherwise the raw text — with anything token-shaped redacted, collapsed
/// onto one line and truncated.
fn error_body(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "empty response body".to_owned();
    }
    let message = match serde_json::from_str::<Value>(trimmed) {
        Ok(value) => error_message(&value),
        Err(_) => trimmed.to_owned(),
    };
    truncate_body(&redact_tokens(&message))
}

/// Redact JWT-shaped strings (`eyJ….…`) so an error can never echo a token.
fn redact_tokens(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(pos) = rest.find("eyJ") {
        let (head, tail) = rest.split_at(pos);
        out.push_str(head);
        // A token ends at whitespace or a quoting/punctuation character.
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ',' | ')'))
            .unwrap_or(tail.len());
        let candidate = &tail[..end];
        if candidate.matches('.').count() == 2 && candidate.len() > 40 {
            out.push_str("[redacted token]");
        } else {
            out.push_str(candidate);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Collapse whitespace and cap a body excerpt so error messages stay small.
fn truncate_body(text: &str) -> String {
    const LIMIT: usize = 300;
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= LIMIT {
        return collapsed;
    }
    let mut out: String = collapsed.chars().take(LIMIT).collect();
    out.push_str("...");
    out
}

fn error_message(value: &Value) -> String {
    value
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use serde_json::json;

    /// A local stand-in for api.beeper.com: records every request it receives
    /// and answers with one canned response. Nothing here leaves the machine —
    /// these tests must never hit the live endpoints (that would email a code).
    struct Mock {
        base: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    fn raw_response(status: u16, body: &str) -> Vec<u8> {
        let reason = match status {
            200 => "OK",
            204 => "No Content",
            403 => "Forbidden",
            500 => "Internal Server Error",
            _ => "Status",
        };
        let mut head = format!("HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n");
        if status != 204 {
            // 204 must not carry a Content-Length or a body.
            head.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        head.push_str("Connection: close\r\n\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(body.as_bytes());
        bytes
    }

    /// Read one full request (head + Content-Length body) from `stream`.
    fn read_request(stream: &mut TcpStream) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return String::from_utf8_lossy(&buf).into_owned(),
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let content_length = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let body_start = header_end + 4;
        while buf.len() < body_start + content_length {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn mock(status: u16, body: &str) -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock listener");
        let addr = listener.local_addr().expect("mock address");
        let response = raw_response(status, body);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming().take(8) {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let request = read_request(&mut stream);
                if let Ok(mut seen) = sink.lock() {
                    seen.push(request);
                }
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        });
        Mock {
            base: format!("http://{addr}"),
            requests,
        }
    }

    fn api(mock: &Mock) -> BeeperApi {
        BeeperApi::new(mock.base.as_str()).expect("build client")
    }

    fn header(request: &str, name: &str) -> Option<String> {
        request
            .lines()
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim().to_owned())
    }

    fn body(request: &str) -> &str {
        request
            .split_once("\r\n\r\n")
            .map(|(_, body)| body)
            .unwrap_or("")
    }

    fn only_request(mock: &Mock) -> String {
        let seen = mock.requests.lock().expect("lock requests");
        assert_eq!(seen.len(), 1, "expected exactly one request");
        seen[0].clone()
    }

    #[tokio::test]
    async fn login_email_accepts_empty_200() {
        let mock = mock(200, "");
        api(&mock)
            .request_email("req-1", "user@example.com")
            .await
            .expect("200 with an empty body must succeed");

        // The request itself must match gomuks/bbctl exactly.
        let request = only_request(&mock);
        assert!(
            request.starts_with("POST /user/login/email HTTP/1.1"),
            "{request}"
        );
        assert_eq!(
            header(&request, "authorization").as_deref(),
            Some("Bearer BEEPER-PRIVATE-API-PLEASE-DONT-USE")
        );
        assert_eq!(
            header(&request, "content-type").as_deref(),
            Some("application/json")
        );
        let sent: Value = serde_json::from_str(body(&request)).expect("request body is JSON");
        assert_eq!(sent.get("request"), Some(&json!("req-1")));
        assert_eq!(sent.get("email"), Some(&json!("user@example.com")));
        assert_eq!(sent.get("appType"), Some(&json!("beeper-lite")));
        assert_eq!(sent.get("onlyExistingAccounts"), Some(&json!(true)));
    }

    #[tokio::test]
    async fn login_email_accepts_204() {
        let mock = mock(204, "");
        api(&mock)
            .request_email("req-1", "user@example.com")
            .await
            .expect("204 must count as success");
    }

    #[tokio::test]
    async fn login_email_ignores_2xx_body() {
        let mock = mock(200, "<html>accepted</html>");
        api(&mock)
            .request_email("req-1", "user@example.com")
            .await
            .expect("any 2xx must count as success, body ignored");
    }

    #[tokio::test]
    async fn start_login_reads_request_id() {
        let mock = mock(
            200,
            r#"{"request":"req-1","type":["email"],"expires":"2026-11-14T00:00:00Z"}"#,
        );
        let request_id = api(&mock).start_login().await.expect("start login");
        assert_eq!(request_id, "req-1");

        let request = only_request(&mock);
        assert!(
            request.starts_with("POST /user/login HTTP/1.1"),
            "{request}"
        );
        // gomuks and bbctl send exactly `{}`.
        assert_eq!(body(&request).trim(), "{}");
    }

    #[tokio::test]
    async fn start_login_empty_body_is_a_clear_error() {
        let mock = mock(200, "");
        match api(&mock).start_login().await {
            Err(ApiError::Unexpected(msg)) => assert!(msg.contains("request id"), "msg: {msg}"),
            other => panic!("expected Unexpected, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn submit_code_reads_token() {
        let mock = mock(
            200,
            r#"{"token":"jwt-value","whoami":{"email":"user@example.com"}}"#,
        );
        let token = api(&mock)
            .submit_code("req-1", "123456")
            .await
            .expect("submit code");
        assert_eq!(token.jwt, "jwt-value");
        assert_eq!(token.account_label().as_deref(), Some("user@example.com"));

        let request = only_request(&mock);
        assert!(
            request.starts_with("POST /user/login/response HTTP/1.1"),
            "{request}"
        );
        let sent: Value = serde_json::from_str(body(&request)).expect("request body is JSON");
        assert_eq!(sent.get("request"), Some(&json!("req-1")));
        assert_eq!(sent.get("response"), Some(&json!("123456")));
        assert_eq!(sent.get("appType"), Some(&json!("beeper-lite")));
        assert_eq!(sent.get("onlyExistingAccounts"), Some(&json!(true)));
    }

    #[tokio::test]
    async fn submit_code_403_surfaces_retries() {
        let mock = mock(403, r#"{"error":"invalid code","retries":2}"#);
        match api(&mock).submit_code("req-1", "000000").await {
            Err(ApiError::CodeRejected { retries }) => assert_eq!(retries, "2"),
            other => panic!("expected CodeRejected, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn submit_code_403_without_json_still_rejects() {
        let mock = mock(403, "");
        match api(&mock).submit_code("req-1", "000000").await {
            Err(ApiError::CodeRejected { retries }) => assert_eq!(retries, "unknown"),
            other => panic!("expected CodeRejected, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn submit_code_empty_200_is_a_clear_error() {
        let mock = mock(200, "");
        match api(&mock).submit_code("req-1", "123456").await {
            Err(ApiError::Unexpected(msg)) => assert!(msg.contains("empty"), "msg: {msg}"),
            other => panic!("expected Unexpected, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn whoami_tolerates_empty_body() {
        let mock = mock(200, "");
        let _ = api(&mock)
            .whoami("access-token")
            .await
            .expect("an empty whoami body must not be a decode error");
    }

    #[tokio::test]
    async fn non_2xx_reports_status_and_body() {
        let mock = mock(500, "upstream exploded");
        match api(&mock).request_email("req-1", "user@example.com").await {
            Err(ApiError::Status { status, message }) => {
                assert_eq!(status, 500);
                assert!(message.contains("upstream exploded"), "message: {message}");
            }
            other => panic!("expected Status, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn non_2xx_body_is_truncated_and_tokens_redacted() {
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1c2VyIn0.c2lnbmF0dXJl";
        let text = format!("{jwt} {}", "x".repeat(1000));
        let mock = mock(500, &text);
        match api(&mock).request_email("req-1", "user@example.com").await {
            Err(ApiError::Status { status, message }) => {
                assert_eq!(status, 500);
                assert!(!message.contains("eyJ"), "token leaked: {message}");
                assert!(message.contains("[redacted token]"), "message: {message}");
                assert!(
                    message.chars().count() <= 303,
                    "message too long: {}",
                    message.chars().count()
                );
            }
            other => panic!("expected Status, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn matrix_login_reports_status_and_body_on_error() {
        let mock = mock(
            403,
            r#"{"errcode":"M_UNKNOWN_TOKEN","error":"Unauthorized"}"#,
        );
        let err = matrix_login(&mock.base, "jwt-value", "DEVICE", "Booplet test")
            .await
            .expect_err("403 must fail");
        let text = err.to_string();
        assert!(text.contains("403"), "{text}");
        assert!(text.contains("Unauthorized"), "{text}");
    }
}
