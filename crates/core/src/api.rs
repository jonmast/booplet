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
            .user_agent(format!("beeper-lite/{}", env!("CARGO_PKG_VERSION")))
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
        expect_success(resp).await.map(|_| ())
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

        let status = resp.status();
        let value: Value = resp.json().await?;
        if !status.is_success() {
            if status.as_u16() == 403 {
                let retries = value
                    .get("retries")
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "unknown".into());
                return Err(ApiError::CodeRejected { retries });
            }
            return Err(ApiError::Status {
                status: status.as_u16(),
                message: error_message(&value),
            });
        }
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

    /// `GET /whoami` — server-side view of bridges. Used only as a fallback when
    /// `com.beeper.bridge_state` account data has not arrived.
    pub async fn whoami(&self, access_token: &str) -> Result<Option<BridgeStateContent>, ApiError> {
        let resp = self
            .http
            .get(format!("{}/whoami", self.base))
            .bearer_auth(access_token)
            .send()
            .await?;
        let status = resp.status();
        let value: Value = resp.json().await?;
        if !status.is_success() {
            return Err(ApiError::Status {
                status: status.as_u16(),
                message: error_message(&value),
            });
        }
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
        .user_agent(format!("beeper-lite/{}", env!("CARGO_PKG_VERSION")))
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
    let status = resp.status();
    let value: Value = resp.json().await?;
    if !status.is_success() {
        anyhow::bail!(
            "Matrix JWT login failed (HTTP {}): {}",
            status.as_u16(),
            error_message(&value)
        );
    }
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
        .user_agent(format!("beeper-lite/{}", env!("CARGO_PKG_VERSION")))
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

async fn parse_json(resp: reqwest::Response) -> Result<Value, ApiError> {
    let status = resp.status();
    let value: Value = resp.json().await?;
    if status.is_success() {
        Ok(value)
    } else {
        Err(ApiError::Status {
            status: status.as_u16(),
            message: error_message(&value),
        })
    }
}

async fn expect_success(resp: reqwest::Response) -> Result<Value, ApiError> {
    parse_json(resp).await
}

fn error_message(value: &Value) -> String {
    value
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}
