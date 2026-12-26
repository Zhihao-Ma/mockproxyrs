// Copyright 2024 mazao
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Nacos 2.3.0 认证、注册/心跳/注销、上游发现与隔离护栏（NAC-01~08）

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use hyper::Method;
use hyper::header::HeaderMap;
use tokio::sync::Notify;
use tokio::sync::broadcast;

use crate::control::error::{ControlError, ControlResult};
use crate::control::types::{NacosStatusResponse, UpsertNacosConnectionInput};
use crate::domain::{
    MockService, NacosAuthMode, NacosConnection, NacosConnectionView, NacosEnvironment,
    NacosInstance, NacosRegisterConfig, NacosRegistrationState, NacosTestResult, RegisterTarget,
    now_ms,
};
use crate::error::MockproxyrsError;
use crate::event::ChangeEvent;
use crate::proxy::client::{UpstreamClient, UpstreamError};
use crate::proxy::server::{NacosResolvedTarget, NacosUpstreamResolver, ResolveUpstreamError};
use crate::repository::MockRepository;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const HEARTBEAT_INTERVAL_MS: i64 = 5000;
const RECONCILE_TICK_MS: u64 = 500;
const REGISTER_MAX_BYTES: usize = 4 * 1024 * 1024;
const DISCOVERY_TTL_MS: i64 = 5000;
const DISCOVERY_STALE_MAX_MS: i64 = 30000;

#[derive(Debug, Clone)]
pub struct NacosApiError {
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
}

impl NacosApiError {
    fn new(code: &'static str, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            message: message.into(),
            retryable,
        }
    }
}

#[derive(Debug, Clone)]
struct TokenState {
    token: String,
    expires_at_ms: i64,
    ttl_ms: i64,
}

#[derive(Debug, Clone)]
struct RegistrationSlot {
    state: NacosRegistrationState,
    target: RegisterTarget,
    connection_id: String,
    attempts: u32,
    next_retry_at_ms: i64,
    last_beat_ms: i64,
    beat_failures: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DiscoveryKey {
    connection_id: String,
    namespace: String,
    group: String,
    service: String,
}

#[derive(Debug, Clone)]
struct DiscoveryCache {
    instances: Vec<NacosInstance>,
    fetched_at_ms: i64,
}

pub struct NacosManager {
    repo: Arc<dyn MockRepository>,
    client: Arc<UpstreamClient>,
    change_tx: broadcast::Sender<ChangeEvent>,
    tokens: Mutex<HashMap<String, TokenState>>,
    login_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    desired: Mutex<HashMap<String, (RegisterTarget, String)>>,
    registrations: Mutex<HashMap<String, RegistrationSlot>>,
    discovery: Mutex<HashMap<DiscoveryKey, DiscoveryCache>>,
    rr: AtomicUsize,
    notify: Arc<Notify>,
}

impl NacosManager {
    pub fn new(
        repo: Arc<dyn MockRepository>,
        change_tx: broadcast::Sender<ChangeEvent>,
    ) -> Arc<Self> {
        Arc::new(Self {
            repo,
            client: Arc::new(UpstreamClient::new()),
            change_tx,
            tokens: Mutex::new(HashMap::new()),
            login_locks: Mutex::new(HashMap::new()),
            desired: Mutex::new(HashMap::new()),
            registrations: Mutex::new(HashMap::new()),
            discovery: Mutex::new(HashMap::new()),
            rr: AtomicUsize::new(0),
            notify: Arc::new(Notify::new()),
        })
    }

    pub fn notify(&self) {
        self.notify.notify_one();
    }

    /// 解析并规范化 serverAddr（逗号分隔多地址）
    pub fn normalize_server_addrs(server_addr: &str) -> ControlResult<Vec<String>> {
        let mut out = Vec::new();
        for raw in server_addr.split(',') {
            let raw = raw.trim();
            if raw.is_empty() {
                continue;
            }
            let parsed = url::Url::parse(raw).map_err(|e| {
                ControlError::field("serverAddr", format!("invalid server address: {}", e))
            })?;
            if parsed.scheme() != "http" && parsed.scheme() != "https" {
                return Err(ControlError::field(
                    "serverAddr",
                    "serverAddr must be http or https",
                ));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(ControlError::field(
                    "serverAddr",
                    "serverAddr must not contain userinfo",
                ));
            }
            if parsed.host_str().is_none() {
                return Err(ControlError::field(
                    "serverAddr",
                    "serverAddr host is required",
                ));
            }
            let path = parsed.path().trim_end_matches('/');
            if !path.is_empty() && path != "/nacos" {
                return Err(ControlError::field(
                    "serverAddr",
                    "serverAddr path must be empty or /nacos",
                ));
            }
            let host = parsed.host_str().unwrap_or("");
            let host_fmt = if host.contains(':') && !host.starts_with('[') {
                format!("[{}]", host)
            } else {
                host.to_string()
            };
            let authority = match parsed.port() {
                Some(port) => format!("{}:{}", host_fmt, port),
                None => host_fmt,
            };
            out.push(format!("{}://{}/nacos", parsed.scheme(), authority));
        }
        if out.is_empty() {
            return Err(ControlError::field("serverAddr", "serverAddr is required"));
        }
        Ok(out)
    }

    pub fn validate_connection_config(conn: &NacosConnection) -> ControlResult<()> {
        Self::normalize_server_addrs(&conn.server_addr)?;
        match conn.auth_mode {
            NacosAuthMode::None => {
                if conn.username.is_some()
                    || conn.password_secret_ref.is_some()
                    || conn.password_env.is_some()
                    || conn.access_token_secret_ref.is_some()
                    || conn.access_token_env.is_some()
                {
                    return Err(ControlError::validation(
                        "auth_mode=none does not accept credential fields",
                        None,
                    ));
                }
            }
            NacosAuthMode::UsernamePassword => {
                if conn.username.as_deref().unwrap_or("").trim().is_empty() {
                    return Err(ControlError::field("username", "username is required"));
                }
                if conn.password_secret_ref.is_some() && conn.password_env.is_some() {
                    return Err(ControlError::validation(
                        "password and password_env are mutually exclusive",
                        None,
                    ));
                }
                if let Some(env) = &conn.password_env
                    && !is_valid_env_name(env)
                {
                    return Err(ControlError::field(
                        "passwordEnv",
                        "invalid environment variable name",
                    ));
                }
                if conn.access_token_env.is_some() || conn.access_token_secret_ref.is_some() {
                    return Err(ControlError::validation(
                        "access token fields are not allowed with username_password auth_mode",
                        None,
                    ));
                }
            }
            NacosAuthMode::AccessToken => {
                if conn.access_token_secret_ref.is_some() && conn.access_token_env.is_some() {
                    return Err(ControlError::validation(
                        "access_token and access_token_env are mutually exclusive",
                        None,
                    ));
                }
                if let Some(env) = &conn.access_token_env
                    && !is_valid_env_name(env)
                {
                    return Err(ControlError::field(
                        "accessTokenEnv",
                        "invalid environment variable name",
                    ));
                }
                if conn.password_env.is_some() || conn.password_secret_ref.is_some() {
                    return Err(ControlError::validation(
                        "username/password fields are not allowed with access_token auth_mode",
                        None,
                    ));
                }
            }
        }
        if conn.timeout_ms < 100 || conn.timeout_ms > 120_000 {
            return Err(ControlError::field(
                "timeoutMs",
                "timeoutMs must be 100..=120000",
            ));
        }
        Ok(())
    }

    // ==================== 凭证与登录 ====================

    async fn resolve_secret_or_env(
        &self,
        secret_ref: Option<&str>,
        env_name: Option<&str>,
        missing_detail: &str,
    ) -> Result<String, NacosApiError> {
        if let Some(secret_ref) = secret_ref {
            match self.repo.get_secret(secret_ref).await {
                Ok(Some(bytes)) => {
                    return String::from_utf8(bytes).map_err(|_| {
                        NacosApiError::new(
                            "NACOS_CREDENTIALS_MISSING",
                            format!("{} stored secret is not valid UTF-8", missing_detail),
                            false,
                        )
                    });
                }
                _ => {
                    return Err(NacosApiError::new(
                        "NACOS_CREDENTIALS_MISSING",
                        format!("{} local secret is missing", missing_detail),
                        false,
                    ));
                }
            }
        }
        if let Some(env_name) = env_name {
            return std::env::var(env_name).map_err(|_| {
                NacosApiError::new(
                    "NACOS_CREDENTIALS_MISSING",
                    format!(
                        "{} environment variable {} is not set",
                        missing_detail, env_name
                    ),
                    false,
                )
            });
        }
        Err(NacosApiError::new(
            "NACOS_CREDENTIALS_MISSING",
            format!("{} credentials are not configured", missing_detail),
            false,
        ))
    }

    fn login_lock(&self, conn_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.login_locks.lock().unwrap();
        map.entry(conn_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    async fn get_token(&self, conn: &NacosConnection) -> Result<Option<String>, NacosApiError> {
        match conn.auth_mode {
            NacosAuthMode::None => Ok(None),
            NacosAuthMode::AccessToken => {
                let token = if let Some(secret_ref) = &conn.access_token_secret_ref {
                    match self.repo.get_secret(secret_ref).await {
                        Ok(Some(bytes)) => String::from_utf8(bytes).map_err(|_| {
                            NacosApiError::new(
                                "NACOS_CREDENTIALS_MISSING",
                                "stored accessToken is not UTF-8",
                                false,
                            )
                        })?,
                        _ => {
                            return Err(NacosApiError::new(
                                "NACOS_CREDENTIALS_MISSING",
                                "access_token secret is missing",
                                false,
                            ));
                        }
                    }
                } else {
                    self.resolve_secret_or_env(
                        None,
                        conn.access_token_env.as_deref(),
                        "accessToken",
                    )
                    .await?
                };
                Ok(Some(token))
            }
            NacosAuthMode::UsernamePassword => {
                let now = now_ms();
                if let Some(state) = self.tokens.lock().unwrap().get(&conn.id).cloned() {
                    let refresh_margin = (state.ttl_ms / 3).clamp(0, 300_000);
                    if now < state.expires_at_ms - refresh_margin {
                        return Ok(Some(state.token));
                    }
                }
                let lock = self.login_lock(&conn.id);
                let _guard = lock.lock().await;
                if let Some(state) = self.tokens.lock().unwrap().get(&conn.id).cloned() {
                    let refresh_margin = (state.ttl_ms / 3).clamp(0, 300_000);
                    if now < state.expires_at_ms - refresh_margin {
                        return Ok(Some(state.token));
                    }
                }
                let password = if let Some(secret_ref) = &conn.password_secret_ref {
                    match self.repo.get_secret(secret_ref).await {
                        Ok(Some(bytes)) => String::from_utf8(bytes).map_err(|_| {
                            NacosApiError::new(
                                "NACOS_CREDENTIALS_MISSING",
                                "stored password is not UTF-8",
                                false,
                            )
                        })?,
                        _ => {
                            return Err(NacosApiError::new(
                                "NACOS_CREDENTIALS_MISSING",
                                "password secret is missing",
                                false,
                            ));
                        }
                    }
                } else {
                    self.resolve_secret_or_env(None, conn.password_env.as_deref(), "password")
                        .await?
                };
                let username = conn.username.clone().unwrap_or_default();
                let bases = Self::normalize_server_addrs(&conn.server_addr).map_err(|e| {
                    NacosApiError::new("NACOS_INVALID_SERVER_ADDR", e.message, false)
                })?;
                let mut last_err = None;
                for base in bases {
                    let url = format!("{}/v1/auth/login", base);
                    let form = url::form_urlencoded::Serializer::new(String::new())
                        .append_pair("username", &username)
                        .append_pair("password", &password)
                        .finish();
                    let mut headers = HeaderMap::new();
                    headers.insert(
                        hyper::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded".parse().unwrap(),
                    );
                    headers.insert(
                        hyper::header::USER_AGENT,
                        format!("mockproxyrs/{}", VERSION).parse().unwrap(),
                    );
                    headers.insert(hyper::header::ACCEPT, "application/json".parse().unwrap());
                    match self
                        .client
                        .simple_request(
                            Method::POST,
                            &url,
                            headers,
                            Some(hyper::body::Bytes::from(form)),
                            conn.tls_verify,
                            conn.timeout_ms,
                            conn.timeout_ms,
                            REGISTER_MAX_BYTES,
                        )
                        .await
                    {
                        Ok(resp) => {
                            if resp.status == 401 || resp.status == 403 {
                                last_err = Some(NacosApiError::new(
                                    "NACOS_AUTH_FAILED",
                                    format!("Nacos login rejected (HTTP {})", resp.status),
                                    false,
                                ));
                                continue;
                            }
                            if !(200..300).contains(&resp.status) {
                                last_err = Some(NacosApiError::new(
                                    "NACOS_AUTH_FAILED",
                                    format!("Nacos login failed (HTTP {})", resp.status),
                                    false,
                                ));
                                continue;
                            }
                            let text = String::from_utf8_lossy(&resp.body);
                            let value: serde_json::Value = match serde_json::from_str(&text) {
                                Ok(v) => v,
                                Err(_) => {
                                    last_err = Some(NacosApiError::new(
                                        "NACOS_AUTH_FAILED",
                                        "Nacos login returned invalid JSON",
                                        false,
                                    ));
                                    continue;
                                }
                            };
                            let Some(token) = value.get("accessToken").and_then(|v| v.as_str())
                            else {
                                last_err = Some(NacosApiError::new(
                                    "NACOS_AUTH_FAILED",
                                    "Nacos login response missing accessToken",
                                    false,
                                ));
                                continue;
                            };
                            let ttl_sec = value
                                .get("tokenTtl")
                                .and_then(|v| v.as_i64())
                                .unwrap_or(18000);
                            let state = TokenState {
                                token: token.to_string(),
                                expires_at_ms: now + ttl_sec * 1000,
                                ttl_ms: ttl_sec * 1000,
                            };
                            let token = state.token.clone();
                            self.tokens.lock().unwrap().insert(conn.id.clone(), state);
                            return Ok(Some(token));
                        }
                        Err(e) => {
                            last_err = Some(map_upstream_error(e));
                        }
                    }
                }
                Err(last_err.unwrap_or_else(|| {
                    NacosApiError::new(
                        "NACOS_UNREACHABLE",
                        "all Nacos server addresses failed",
                        true,
                    )
                }))
            }
        }
    }

    fn invalidate_token(&self, conn_id: &str) {
        self.tokens.lock().unwrap().remove(conn_id);
    }

    async fn request(
        &self,
        conn: &NacosConnection,
        method: Method,
        path: &str,
        form: Option<String>,
    ) -> Result<(u16, String), NacosApiError> {
        let bases = Self::normalize_server_addrs(&conn.server_addr)
            .map_err(|e| NacosApiError::new("NACOS_INVALID_SERVER_ADDR", e.message, false))?;
        let mut last_err: Option<NacosApiError> = None;
        for base in bases {
            for attempt in 0..2 {
                let token = self.get_token(conn).await?;
                let mut url = format!("{}{}", base, path);
                if let Some(token) = &token {
                    let sep = if url.contains('?') { '&' } else { '?' };
                    url.push(sep);
                    url.push_str("accessToken=");
                    url.push_str(
                        &url::form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>(),
                    );
                }
                let mut headers = HeaderMap::new();
                headers.insert(
                    hyper::header::USER_AGENT,
                    format!("mockproxyrs/{}", VERSION).parse().unwrap(),
                );
                headers.insert(hyper::header::ACCEPT, "application/json".parse().unwrap());
                let body = if let Some(form) = &form {
                    headers.insert(
                        hyper::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded".parse().unwrap(),
                    );
                    Some(hyper::body::Bytes::from(form.clone()))
                } else {
                    None
                };
                let result = self
                    .client
                    .simple_request(
                        method.clone(),
                        &url,
                        headers,
                        body,
                        conn.tls_verify,
                        conn.timeout_ms,
                        conn.timeout_ms,
                        REGISTER_MAX_BYTES,
                    )
                    .await;
                match result {
                    Ok(resp) => {
                        let text = String::from_utf8_lossy(&resp.body).into_owned();
                        if (resp.status == 401 || resp.status == 403) || is_auth_error_text(&text) {
                            if conn.auth_mode == NacosAuthMode::UsernamePassword && attempt == 0 {
                                self.invalidate_token(&conn.id);
                                continue;
                            }
                            if conn.auth_mode == NacosAuthMode::AccessToken {
                                return Err(NacosApiError::new(
                                    "NACOS_AUTH_FAILED",
                                    "preconfigured accessToken rejected; it has no TTL and will not auto-refresh",
                                    false,
                                ));
                            }
                            return Err(NacosApiError::new(
                                "NACOS_AUTH_FAILED",
                                format!("Nacos authentication failed (HTTP {})", resp.status),
                                false,
                            ));
                        }
                        if !(200..300).contains(&resp.status) {
                            last_err = Some(NacosApiError::new(
                                "NACOS_UNREACHABLE",
                                format!(
                                    "Nacos returned HTTP {}: {}",
                                    resp.status,
                                    truncate(&text, 200)
                                ),
                                true,
                            ));
                            break;
                        }
                        return Ok((resp.status, text));
                    }
                    Err(e) => {
                        last_err = Some(map_upstream_error(e));
                        break;
                    }
                }
            }
            if last_err.as_ref().is_some_and(|e| !e.retryable) {
                break;
            }
        }
        Err(last_err.unwrap_or_else(|| {
            NacosApiError::new(
                "NACOS_UNREACHABLE",
                "all Nacos server addresses failed",
                true,
            )
        }))
    }

    fn grouped_service(group: &str, service: &str) -> String {
        format!("{}@@{}", group, service)
    }

    fn namespace_param(namespace: &str) -> Option<(&'static str, &str)> {
        if namespace.is_empty() || namespace == "public" {
            None
        } else {
            Some(("namespaceId", namespace))
        }
    }

    pub async fn get_connection(&self, id: &str) -> ControlResult<NacosConnection> {
        self.repo
            .get_nacos_connection(id)
            .await
            .map_err(ControlError::from)?
            .ok_or_else(|| ControlError::not_found("connection", id))
    }

    async fn register_instance(
        &self,
        conn: &NacosConnection,
        target: &RegisterTarget,
    ) -> Result<(), NacosApiError> {
        let grouped = Self::grouped_service(&target.group, &target.service_name);
        let form = {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            ser.append_pair("serviceName", &grouped);
            if let Some((k, v)) = Self::namespace_param(&target.namespace) {
                ser.append_pair(k, v);
            }
            ser.append_pair("ip", &target.ip);
            ser.append_pair("port", &target.port.to_string());
            ser.append_pair("clusterName", "DEFAULT");
            ser.append_pair("weight", "1");
            ser.append_pair("enabled", "true");
            ser.append_pair("healthy", "true");
            ser.append_pair("ephemeral", "true");
            let mut metadata = target.metadata.clone();
            metadata.insert("mockproxy".into(), "true".into());
            let metadata_json = serde_json::to_string(&metadata).unwrap_or_else(|_| "{}".into());
            ser.append_pair("metadata", &metadata_json);
            ser.finish()
        };
        let (status, text) = self
            .request(conn, Method::POST, "/v1/ns/instance", Some(form))
            .await?;
        if (200..300).contains(&status) && response_ok(&text) {
            Ok(())
        } else {
            Err(NacosApiError::new(
                "NACOS_REGISTER_FAILED",
                format!(
                    "Nacos register failed (HTTP {}): {}",
                    status,
                    truncate(&text, 200)
                ),
                true,
            ))
        }
    }

    async fn deregister_instance(
        &self,
        conn: &NacosConnection,
        target: &RegisterTarget,
    ) -> Result<(), NacosApiError> {
        let grouped = Self::grouped_service(&target.group, &target.service_name);
        let path = {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            ser.append_pair("serviceName", &grouped);
            if let Some((k, v)) = Self::namespace_param(&target.namespace) {
                ser.append_pair(k, v);
            }
            ser.append_pair("ip", &target.ip);
            ser.append_pair("port", &target.port.to_string());
            ser.append_pair("clusterName", "DEFAULT");
            ser.append_pair("ephemeral", "true");
            format!("/v1/ns/instance?{}", ser.finish())
        };
        let (status, text) = match self.request(conn, Method::DELETE, &path, None).await {
            Ok(v) => v,
            Err(e) => return Err(e),
        };
        if ((200..300).contains(&status) && response_ok(&text))
            || status == 404
            || text.to_ascii_lowercase().contains("not found")
        {
            Ok(())
        } else {
            Err(NacosApiError::new(
                "NACOS_DEREGISTER_FAILED",
                format!(
                    "Nacos deregister failed (HTTP {}): {}",
                    status,
                    truncate(&text, 200)
                ),
                true,
            ))
        }
    }

    async fn send_beat(
        &self,
        conn: &NacosConnection,
        target: &RegisterTarget,
    ) -> Result<(), NacosApiError> {
        let grouped = Self::grouped_service(&target.group, &target.service_name);
        let mut metadata = target.metadata.clone();
        metadata.insert("mockproxy".into(), "true".into());
        let beat = serde_json::json!({
            "cluster": "DEFAULT",
            "ip": target.ip,
            "port": target.port,
            "weight": 1,
            "metadata": metadata,
            "scheduled": true,
            "ephemeral": true,
            "serviceName": grouped,
            "namespaceId": if target.namespace.is_empty() { "public" } else { target.namespace.as_str() },
        });
        let path = {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            ser.append_pair("serviceName", &grouped);
            if let Some((k, v)) = Self::namespace_param(&target.namespace) {
                ser.append_pair(k, v);
            }
            ser.append_pair("ip", &target.ip);
            ser.append_pair("port", &target.port.to_string());
            ser.append_pair("beat", &beat.to_string());
            format!("/v1/ns/instance/beat?{}", ser.finish())
        };
        let (status, text) = self.request(conn, Method::PUT, &path, None).await?;
        if !(200..300).contains(&status) {
            return Err(NacosApiError::new(
                "NACOS_HEARTBEAT_FAILED",
                format!("heartbeat failed (HTTP {})", status),
                true,
            ));
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            if v.get("clientBeatInterval").is_some() {
                return Ok(());
            }
            if let Some(code) = v.get("code").and_then(|c| c.as_i64())
                && code == 10200
            {
                return Ok(());
            }
        }
        if text.trim().eq_ignore_ascii_case("ok") {
            return Ok(());
        }
        Err(NacosApiError::new(
            "NACOS_HEARTBEAT_FAILED",
            format!("unexpected heartbeat response: {}", truncate(&text, 120)),
            true,
        ))
    }

    // ==================== 护栏校验（NAC-04） ====================

    pub async fn validate_registration(&self, service: &MockService) -> ControlResult<()> {
        let Some(reg) = &service.nacos_register else {
            return Ok(());
        };
        if !reg.enabled {
            return Ok(());
        }
        self.validate_register_config(reg, &service.id).await
    }

    async fn validate_register_config(
        &self,
        reg: &NacosRegisterConfig,
        service_id: &str,
    ) -> ControlResult<()> {
        if reg.connection_id.trim().is_empty() {
            return Err(ControlError::field(
                "nacosRegister.connectionId",
                "connectionId is required when nacosRegister is enabled",
            ));
        }
        if reg.service_name.trim().is_empty() || reg.service_name.len() > 255 {
            return Err(ControlError::field(
                "nacosRegister.serviceName",
                "serviceName must be 1..=255 chars",
            ));
        }
        if reg.service_name.contains("@@") {
            return Err(ControlError::field(
                "nacosRegister.serviceName",
                "serviceName must not contain @@",
            ));
        }
        let ip: IpAddr = reg.advertise_ip.trim().parse().map_err(|_| {
            ControlError::new(
                "NACOS_INVALID_ADVERTISE_IP",
                "nacosRegister.advertiseIp must be a literal IP address",
            )
        })?;
        let is_broadcast = matches!(ip, IpAddr::V4(v4) if v4.is_broadcast());
        if ip.is_unspecified() || ip.is_multicast() || is_broadcast {
            return Err(ControlError::new(
                "NACOS_INVALID_ADVERTISE_IP",
                "advertiseIp must not be unspecified/multicast/broadcast",
            ));
        }
        let Some(conn) = self
            .repo
            .get_nacos_connection(&reg.connection_id)
            .await
            .map_err(ControlError::from)?
        else {
            return Err(ControlError::not_found("connection", &reg.connection_id));
        };
        match conn.environment {
            NacosEnvironment::Prod => {
                return Err(ControlError::new(
                    "NACOS_PRODUCTION_BLOCKED",
                    "Nacos registration is blocked for prod connections",
                ));
            }
            NacosEnvironment::Unknown => {
                return Err(ControlError::new(
                    "NACOS_ENVIRONMENT_UNVERIFIED",
                    "Nacos connection environment must be classified as dev or test before registration",
                ));
            }
            NacosEnvironment::Dev | NacosEnvironment::Test => {}
        }
        let effective_ns = reg
            .namespace
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&conn.namespace);
        let effective_group = reg
            .group
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&conn.group_name);
        let shared_default = (effective_ns.trim().is_empty() || effective_ns == "public")
            || (effective_group.trim().is_empty() || effective_group == "DEFAULT_GROUP");
        if shared_default && !reg.allow_shared_target {
            return Err(ControlError::new(
                "NACOS_SHARED_TARGET_CONFIRMATION_REQUIRED",
                "targeting a shared/default Nacos namespace or group requires allowSharedTarget=true confirmation",
            ));
        }
        // 同一 (connection, namespace, group, serviceName) 只能映射一个启用注册的 MockService
        let services = self
            .repo
            .list_services()
            .await
            .map_err(ControlError::from)?;
        for other in services {
            if other.id == service_id {
                continue;
            }
            let Some(other_reg) = &other.nacos_register else {
                continue;
            };
            if !other_reg.enabled {
                continue;
            }
            let Some(other_conn) = self
                .repo
                .get_nacos_connection(&other_reg.connection_id)
                .await
                .map_err(ControlError::from)?
            else {
                continue;
            };
            let other_ns = other_reg
                .namespace
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&other_conn.namespace);
            let other_group = other_reg
                .group
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&other_conn.group_name);
            if other_reg.connection_id == reg.connection_id
                && other_ns == effective_ns
                && other_group == effective_group
                && other_reg.service_name == reg.service_name
            {
                return Err(ControlError::new(
                    "NACOS_SERVICE_NAME_CONFLICT",
                    format!(
                        "Nacos registration target already used by service {}",
                        other.id
                    ),
                )
                .with_details(serde_json::json!({"conflictingServiceId": other.id})));
            }
        }
        Ok(())
    }

    // ==================== 注册生命周期 / reconcile ====================

    fn broadcast_registration(&self, service_id: &str, state: &NacosRegistrationState) {
        let _ = self.change_tx.send(ChangeEvent::NacosRegistration {
            service_id: service_id.to_string(),
            registration: state.clone(),
        });
    }

    pub fn registration_state(&self, service_id: &str) -> NacosRegistrationState {
        self.registrations
            .lock()
            .unwrap()
            .get(service_id)
            .map(|s| s.state.clone())
            .unwrap_or(NacosRegistrationState::Disabled)
    }

    pub async fn set_desired(
        &self,
        service_id: &str,
        service: &MockService,
        bound_port: u16,
    ) -> ControlResult<()> {
        let Some(reg) = &service.nacos_register else {
            return Ok(());
        };
        if !reg.enabled {
            self.clear_desired(service_id);
            return Ok(());
        }
        self.validate_registration(service).await?;
        let conn = self.get_connection(&reg.connection_id).await?;
        let namespace = reg
            .namespace
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| conn.namespace.clone());
        let group = reg
            .group
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| conn.group_name.clone());
        let ns_norm = if namespace.trim().is_empty() {
            "public".to_string()
        } else {
            namespace
        };
        let group_norm = if group.trim().is_empty() {
            "DEFAULT_GROUP".to_string()
        } else {
            group
        };
        let mut metadata = reg.metadata.clone();
        metadata.insert("mockproxy".into(), "true".into());
        let target = RegisterTarget {
            connection_id: reg.connection_id.clone(),
            service_name: reg.service_name.trim().to_string(),
            namespace: ns_norm,
            group: group_norm,
            ip: reg.advertise_ip.trim().to_string(),
            port: bound_port,
            metadata,
        };
        let changed = {
            let mut desired = self.desired.lock().unwrap();
            let changed = desired
                .get(service_id)
                .map(|(t, c)| t != &target || c != &reg.connection_id)
                .unwrap_or(true);
            desired.insert(
                service_id.to_string(),
                (target.clone(), reg.connection_id.clone()),
            );
            changed
        };
        if changed {
            let state = NacosRegistrationState::Pending {
                target: Some(target.clone()),
            };
            self.registrations.lock().unwrap().insert(
                service_id.to_string(),
                RegistrationSlot {
                    state: state.clone(),
                    target,
                    connection_id: reg.connection_id.clone(),
                    attempts: 0,
                    next_retry_at_ms: 0,
                    last_beat_ms: 0,
                    beat_failures: 0,
                },
            );
            self.broadcast_registration(service_id, &state);
        }
        self.notify();
        Ok(())
    }

    pub fn clear_desired(&self, service_id: &str) {
        self.desired.lock().unwrap().remove(service_id);
        let mut regs = self.registrations.lock().unwrap();
        let state = NacosRegistrationState::Disabled;
        if let Some(slot) = regs.get_mut(service_id) {
            slot.state = state.clone();
        }
        drop(regs);
        self.broadcast_registration(service_id, &state);
    }

    pub fn remove_service(&self, service_id: &str) {
        self.desired.lock().unwrap().remove(service_id);
        self.registrations.lock().unwrap().remove(service_id);
    }

    /// 停止时注销（最多 2s，由调用方控制超时）；失败返回错误字符串但不阻塞本地停止
    pub async fn deregister_service(&self, service_id: &str) -> Option<String> {
        self.desired.lock().unwrap().remove(service_id);
        let slot = self
            .registrations
            .lock()
            .unwrap()
            .get(service_id)
            .cloned()?;
        let state = NacosRegistrationState::Deregistering {
            target: slot.target.clone(),
        };
        if let Some(s) = self.registrations.lock().unwrap().get_mut(service_id) {
            s.state = state.clone();
        }
        self.broadcast_registration(service_id, &state);
        let conn = match self.repo.get_nacos_connection(&slot.connection_id).await {
            Ok(Some(c)) => c,
            _ => {
                let state = NacosRegistrationState::Error {
                    target: Some(slot.target.clone()),
                    code: "NACOS_CONNECTION_NOT_FOUND".into(),
                    message: "connection not found during deregister".into(),
                };
                if let Some(s) = self.registrations.lock().unwrap().get_mut(service_id) {
                    s.state = state.clone();
                }
                self.broadcast_registration(service_id, &state);
                return Some("connection not found".into());
            }
        };
        match self.deregister_instance(&conn, &slot.target).await {
            Ok(()) => {
                let state = NacosRegistrationState::Disabled;
                if let Some(s) = self.registrations.lock().unwrap().get_mut(service_id) {
                    s.state = state.clone();
                }
                self.broadcast_registration(service_id, &state);
                None
            }
            Err(e) => {
                let state = NacosRegistrationState::Error {
                    target: Some(slot.target.clone()),
                    code: e.code.into(),
                    message: e.message.clone(),
                };
                if let Some(s) = self.registrations.lock().unwrap().get_mut(service_id) {
                    s.state = state.clone();
                }
                self.broadcast_registration(service_id, &state);
                Some(e.message)
            }
        }
    }

    pub fn retry_registration(&self, service_id: &str) -> ControlResult<()> {
        let desired = self.desired.lock().unwrap().get(service_id).cloned();
        let Some((target, conn_id)) = desired else {
            return Err(ControlError::new(
                "SERVICE_NOT_RUNNING",
                "service has no active Nacos registration desired state",
            ));
        };
        let mut regs = self.registrations.lock().unwrap();
        let slot = regs
            .entry(service_id.to_string())
            .or_insert(RegistrationSlot {
                state: NacosRegistrationState::Pending {
                    target: Some(target.clone()),
                },
                target,
                connection_id: conn_id,
                attempts: 0,
                next_retry_at_ms: 0,
                last_beat_ms: 0,
                beat_failures: 0,
            });
        slot.attempts = 0;
        slot.next_retry_at_ms = 0;
        if let NacosRegistrationState::Error { .. } | NacosRegistrationState::Retrying { .. } =
            &slot.state
        {
            slot.state = NacosRegistrationState::Pending {
                target: Some(slot.target.clone()),
            };
        }
        drop(regs);
        self.notify();
        Ok(())
    }

    pub fn start_reconcile_loop(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = this.notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(RECONCILE_TICK_MS)) => {}
                }
                this.reconcile_all().await;
            }
        })
    }

    async fn reconcile_all(&self) {
        let desired: Vec<(String, RegisterTarget, String)> = {
            let map = self.desired.lock().unwrap();
            map.iter()
                .map(|(sid, (target, conn_id))| (sid.clone(), target.clone(), conn_id.clone()))
                .collect()
        };
        for (service_id, target, conn_id) in desired {
            self.reconcile_service(&service_id, &target, &conn_id).await;
        }
    }

    async fn reconcile_service(&self, service_id: &str, target: &RegisterTarget, conn_id: &str) {
        let now = now_ms();
        let slot = self.registrations.lock().unwrap().get(service_id).cloned();
        let slot = match slot {
            Some(slot) => slot,
            None => {
                let state = NacosRegistrationState::Pending {
                    target: Some(target.clone()),
                };
                self.registrations.lock().unwrap().insert(
                    service_id.to_string(),
                    RegistrationSlot {
                        state: state.clone(),
                        target: target.clone(),
                        connection_id: conn_id.to_string(),
                        attempts: 0,
                        next_retry_at_ms: 0,
                        last_beat_ms: 0,
                        beat_failures: 0,
                    },
                );
                self.broadcast_registration(service_id, &state);
                return;
            }
        };
        match &slot.state {
            NacosRegistrationState::Disabled
            | NacosRegistrationState::Pending { .. }
            | NacosRegistrationState::Registering { .. }
            | NacosRegistrationState::Deregistering { .. }
            | NacosRegistrationState::Error { .. } => {
                if matches!(slot.state, NacosRegistrationState::Disabled) {
                    let state = NacosRegistrationState::Pending {
                        target: Some(target.clone()),
                    };
                    self.set_slot_state(service_id, state.clone(), Some(target.clone()), conn_id);
                    self.broadcast_registration(service_id, &state);
                } else if matches!(slot.state, NacosRegistrationState::Pending { .. }) {
                    self.do_register(service_id, target, conn_id).await;
                }
            }
            NacosRegistrationState::Registered { .. } => {
                if slot.target != *target || slot.connection_id != conn_id {
                    let state = NacosRegistrationState::Deregistering {
                        target: slot.target.clone(),
                    };
                    self.set_slot_state(service_id, state.clone(), Some(target.clone()), conn_id);
                    self.broadcast_registration(service_id, &state);
                    if let Ok(Some(conn)) =
                        self.repo.get_nacos_connection(&slot.connection_id).await
                    {
                        let _ = self.deregister_instance(&conn, &slot.target).await;
                    }
                    let state = NacosRegistrationState::Pending {
                        target: Some(target.clone()),
                    };
                    self.set_slot_state(service_id, state.clone(), Some(target.clone()), conn_id);
                    self.broadcast_registration(service_id, &state);
                    self.do_register(service_id, target, conn_id).await;
                } else if now - slot.last_beat_ms >= HEARTBEAT_INTERVAL_MS {
                    let conn = match self.repo.get_nacos_connection(conn_id).await {
                        Ok(Some(c)) => c,
                        _ => return,
                    };
                    match self.send_beat(&conn, target).await {
                        Ok(()) => {
                            let state = NacosRegistrationState::Registered {
                                target: target.clone(),
                                registered_at_ms: now,
                                last_heartbeat_ok_ms: now,
                                heartbeat_degraded: false,
                            };
                            let mut regs = self.registrations.lock().unwrap();
                            if let Some(s) = regs.get_mut(service_id) {
                                s.last_beat_ms = now;
                                s.beat_failures = 0;
                                let was_degraded = matches!(
                                    &s.state,
                                    NacosRegistrationState::Registered {
                                        heartbeat_degraded: true,
                                        ..
                                    }
                                );
                                s.state = state.clone();
                                drop(regs);
                                if was_degraded {
                                    self.broadcast_registration(service_id, &state);
                                }
                            }
                        }
                        Err(e) => {
                            let mut failures = slot.beat_failures + 1;
                            let mut regs = self.registrations.lock().unwrap();
                            if let Some(s) = regs.get_mut(service_id) {
                                s.beat_failures = failures;
                                if failures >= 3 {
                                    let state = NacosRegistrationState::Retrying {
                                        target: target.clone(),
                                        attempts: 1,
                                        next_retry_at_ms: now + 1000,
                                        last_error: e.message.clone(),
                                    };
                                    s.attempts = 1;
                                    s.next_retry_at_ms = now + 1000;
                                    s.state = state.clone();
                                    drop(regs);
                                    self.broadcast_registration(service_id, &state);
                                } else {
                                    let state = NacosRegistrationState::Registered {
                                        target: target.clone(),
                                        registered_at_ms: now,
                                        last_heartbeat_ok_ms: now,
                                        heartbeat_degraded: true,
                                    };
                                    s.state = state.clone();
                                    drop(regs);
                                    self.broadcast_registration(service_id, &state);
                                }
                            }
                            let _ = &mut failures;
                        }
                    }
                }
            }
            NacosRegistrationState::Retrying {
                attempts,
                next_retry_at_ms,
                ..
            } => {
                if now >= *next_retry_at_ms {
                    if slot.target != *target || slot.connection_id != conn_id {
                        let state = NacosRegistrationState::Pending {
                            target: Some(target.clone()),
                        };
                        self.set_slot_state(
                            service_id,
                            state.clone(),
                            Some(target.clone()),
                            conn_id,
                        );
                        self.broadcast_registration(service_id, &state);
                        self.do_register(service_id, target, conn_id).await;
                    } else {
                        let _ = attempts;
                        self.do_register(service_id, target, conn_id).await;
                    }
                }
            }
        }
    }

    fn set_slot_state(
        &self,
        service_id: &str,
        state: NacosRegistrationState,
        target: Option<RegisterTarget>,
        conn_id: &str,
    ) {
        let mut regs = self.registrations.lock().unwrap();
        let slot = regs.entry(service_id.to_string()).or_insert_with(|| {
            let target = target.clone().unwrap_or_else(|| RegisterTarget {
                connection_id: conn_id.to_string(),
                service_name: String::new(),
                namespace: "public".into(),
                group: "DEFAULT_GROUP".into(),
                ip: String::new(),
                port: 0,
                metadata: BTreeMap::new(),
            });
            RegistrationSlot {
                state: state.clone(),
                target,
                connection_id: conn_id.to_string(),
                attempts: 0,
                next_retry_at_ms: 0,
                last_beat_ms: 0,
                beat_failures: 0,
            }
        });
        if let Some(target) = target {
            slot.target = target;
        }
        slot.connection_id = conn_id.to_string();
        slot.state = state;
    }

    async fn do_register(&self, service_id: &str, target: &RegisterTarget, conn_id: &str) {
        let state = NacosRegistrationState::Registering {
            target: target.clone(),
        };
        self.set_slot_state(service_id, state.clone(), Some(target.clone()), conn_id);
        self.broadcast_registration(service_id, &state);
        let conn = match self.repo.get_nacos_connection(conn_id).await {
            Ok(Some(c)) => c,
            _ => {
                let state = NacosRegistrationState::Error {
                    target: Some(target.clone()),
                    code: "NACOS_CONNECTION_NOT_FOUND".into(),
                    message: "connection not found".into(),
                };
                self.set_slot_state(service_id, state.clone(), Some(target.clone()), conn_id);
                self.broadcast_registration(service_id, &state);
                return;
            }
        };
        match self.register_instance(&conn, target).await {
            Ok(()) => {
                let now = now_ms();
                let state = NacosRegistrationState::Registered {
                    target: target.clone(),
                    registered_at_ms: now,
                    last_heartbeat_ok_ms: now,
                    heartbeat_degraded: false,
                };
                self.set_slot_state(service_id, state.clone(), Some(target.clone()), conn_id);
                {
                    let mut regs = self.registrations.lock().unwrap();
                    if let Some(slot) = regs.get_mut(service_id) {
                        slot.attempts = 0;
                        slot.next_retry_at_ms = 0;
                        slot.last_beat_ms = now;
                        slot.beat_failures = 0;
                    }
                }
                self.broadcast_registration(service_id, &state);
            }
            Err(e) => {
                if !e.retryable {
                    let state = NacosRegistrationState::Error {
                        target: Some(target.clone()),
                        code: e.code.into(),
                        message: e.message.clone(),
                    };
                    self.set_slot_state(service_id, state.clone(), Some(target.clone()), conn_id);
                    self.broadcast_registration(service_id, &state);
                    return;
                }
                let now = now_ms();
                let attempts = self
                    .registrations
                    .lock()
                    .unwrap()
                    .get(service_id)
                    .map(|s| s.attempts + 1)
                    .unwrap_or(1);
                let backoff_ms = backoff_ms(attempts);
                let state = NacosRegistrationState::Retrying {
                    target: target.clone(),
                    attempts,
                    next_retry_at_ms: now + backoff_ms,
                    last_error: e.message.clone(),
                };
                self.set_slot_state(service_id, state.clone(), Some(target.clone()), conn_id);
                {
                    let mut regs = self.registrations.lock().unwrap();
                    if let Some(slot) = regs.get_mut(service_id) {
                        slot.attempts = attempts;
                        slot.next_retry_at_ms = now + backoff_ms;
                    }
                }
                self.broadcast_registration(service_id, &state);
            }
        }
    }

    pub async fn shutdown_all(&self) {
        let ids: Vec<String> = self.desired.lock().unwrap().keys().cloned().collect();
        let fut = async {
            for id in ids {
                self.deregister_service(&id).await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), fut).await;
    }

    // ==================== 连接测试 ====================

    pub async fn test_connection(&self, id: &str) -> ControlResult<NacosTestResult> {
        let conn = self.get_connection(id).await?;
        let started = std::time::Instant::now();
        let endpoints = ["/v1/ns/operator/metrics", "/v1/console/namespaces"];
        let mut last_err = None;
        for path in endpoints {
            match self.request(&conn, Method::GET, path, None).await {
                Ok((status, _)) => {
                    return Ok(NacosTestResult {
                        ok: (200..300).contains(&status),
                        latency_ms: started.elapsed().as_millis() as u64,
                        message: if (200..300).contains(&status) {
                            None
                        } else {
                            Some(format!("HTTP {}", status))
                        },
                    });
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }
        let e = last_err
            .unwrap_or_else(|| NacosApiError::new("NACOS_UNREACHABLE", "unreachable", true));
        Ok(NacosTestResult {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            message: Some(format!("{}: {}", e.code, e.message)),
        })
    }

    async fn list_instances(
        &self,
        conn: &NacosConnection,
        namespace: &str,
        group: &str,
        service: &str,
    ) -> Result<Vec<NacosInstance>, NacosApiError> {
        let grouped = Self::grouped_service(group, service);
        let path = {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            ser.append_pair("serviceName", &grouped);
            ser.append_pair("healthyOnly", "true");
            if let Some((k, v)) = Self::namespace_param(namespace) {
                ser.append_pair(k, v);
            }
            format!("/v1/ns/instance/list?{}", ser.finish())
        };
        let (status, text) = self.request(conn, Method::GET, &path, None).await?;
        if !(200..300).contains(&status) {
            return Err(NacosApiError::new(
                "NACOS_UNREACHABLE",
                format!("instance list HTTP {}", status),
                true,
            ));
        }
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| {
            NacosApiError::new(
                "NACOS_UNREACHABLE",
                "invalid JSON from Nacos instance list",
                true,
            )
        })?;
        let data = value.get("data").unwrap_or(&value);
        if let Some(code) = data.get("code").and_then(|c| c.as_i64())
            && code != 0
        {
            return Err(NacosApiError::new(
                "NACOS_UNREACHABLE",
                format!("Nacos instance list error code {}", code),
                true,
            ));
        }
        let hosts = data
            .get("hosts")
            .and_then(|h| h.as_array())
            .cloned()
            .unwrap_or_default();
        let mut instances = Vec::with_capacity(hosts.len());
        for host in hosts {
            let ip = host
                .get("ip")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let port = host.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            if ip.is_empty() || port == 0 {
                continue;
            }
            let weight = host.get("weight").and_then(|v| v.as_f64()).unwrap_or(1.0);
            let healthy = host
                .get("healthy")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let enabled = host
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let mut metadata = BTreeMap::new();
            if let Some(meta) = host.get("metadata").and_then(|m| m.as_object()) {
                for (k, v) in meta {
                    if let Some(s) = v.as_str() {
                        metadata.insert(k.clone(), s.to_string());
                    } else {
                        metadata.insert(k.clone(), v.to_string());
                    }
                }
            }
            instances.push(NacosInstance {
                ip,
                port,
                weight,
                healthy,
                enabled,
                metadata,
            });
        }
        Ok(instances)
    }

    // ==================== 状态视图 ====================

    pub async fn connection_view(&self, conn: &NacosConnection) -> NacosConnectionView {
        let has_password = match (&conn.password_secret_ref, &conn.password_env) {
            (Some(secret_ref), _) => matches!(self.repo.get_secret(secret_ref).await, Ok(Some(_))),
            (None, Some(env)) => std::env::var(env).is_ok(),
            _ => false,
        };
        let has_token = match (&conn.access_token_secret_ref, &conn.access_token_env) {
            (Some(secret_ref), _) => matches!(self.repo.get_secret(secret_ref).await, Ok(Some(_))),
            (None, Some(env)) => std::env::var(env).is_ok(),
            _ => false,
        };
        NacosConnectionView {
            id: conn.id.clone(),
            key: conn.key.clone(),
            name: conn.name.clone(),
            server_addr: conn.server_addr.clone(),
            namespace: conn.namespace.clone(),
            group_name: conn.group_name.clone(),
            environment: conn.environment,
            auth_mode: conn.auth_mode,
            username: conn.username.clone(),
            has_password: has_password || has_token,
            password_env: conn.password_env.clone(),
            access_token_env: conn.access_token_env.clone(),
            tls_verify: conn.tls_verify,
            timeout_ms: conn.timeout_ms,
            created_at_ms: conn.created_at_ms,
            updated_at_ms: conn.updated_at_ms,
        }
    }

    pub async fn status(&self) -> ControlResult<NacosStatusResponse> {
        let conns = self
            .repo
            .list_nacos_connections()
            .await
            .map_err(ControlError::from)?;
        let mut views = Vec::with_capacity(conns.len());
        for c in &conns {
            views.push(self.connection_view(c).await);
        }
        let registrations: BTreeMap<String, NacosRegistrationState> = self
            .registrations
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.state.clone()))
            .collect();
        Ok(NacosStatusResponse {
            connections: views,
            registrations,
            test: None,
        })
    }
}

#[async_trait]
impl NacosUpstreamResolver for NacosManager {
    async fn resolve_nacos(
        &self,
        connection_id: &str,
        service_name: &str,
        namespace: Option<&str>,
        group: Option<&str>,
        _healthy_only: bool,
        exclude_addr: Option<&str>,
    ) -> Result<NacosResolvedTarget, ResolveUpstreamError> {
        let conn = self
            .repo
            .get_nacos_connection(connection_id)
            .await
            .map_err(|e| ResolveUpstreamError::Unavailable(e.to_string()))?
            .ok_or_else(|| {
                ResolveUpstreamError::Unavailable("nacos connection not found".into())
            })?;
        let ns = namespace
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&conn.namespace);
        let ns = if ns.is_empty() { "public" } else { ns };
        let grp = group
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&conn.group_name);
        let grp = if grp.is_empty() { "DEFAULT_GROUP" } else { grp };
        let key = DiscoveryKey {
            connection_id: connection_id.to_string(),
            namespace: ns.to_string(),
            group: grp.to_string(),
            service: service_name.to_string(),
        };
        let now = now_ms();
        let cached = self.discovery.lock().unwrap().get(&key).cloned();
        let instances = if let Some(cache) = &cached
            && now - cache.fetched_at_ms <= DISCOVERY_TTL_MS
            && !cache.instances.is_empty()
        {
            cache.instances.clone()
        } else {
            match self.list_instances(&conn, ns, grp, service_name).await {
                Ok(instances) => {
                    self.discovery.lock().unwrap().insert(
                        key.clone(),
                        DiscoveryCache {
                            instances: instances.clone(),
                            fetched_at_ms: now,
                        },
                    );
                    instances
                }
                Err(e) => {
                    if let Some(cache) = &cached
                        && !cache.instances.is_empty()
                        && now - cache.fetched_at_ms <= DISCOVERY_STALE_MAX_MS
                    {
                        cache.instances.clone()
                    } else {
                        return Err(ResolveUpstreamError::Unavailable(e.message));
                    }
                }
            }
        };
        let mut filtered: Vec<NacosInstance> = instances
            .into_iter()
            .filter(|i| i.healthy && i.enabled && i.weight > 0.0 && !i.is_mockproxy())
            .filter(|i| exclude_addr.map(|ex| i.address() != ex).unwrap_or(true))
            .collect();
        if filtered.is_empty() {
            self.discovery.lock().unwrap().insert(
                key,
                DiscoveryCache {
                    instances: Vec::new(),
                    fetched_at_ms: now,
                },
            );
            return Err(ResolveUpstreamError::NoInstance);
        }
        filtered.sort_by(|a, b| (a.ip.as_str(), a.port).cmp(&(b.ip.as_str(), b.port)));
        let idx = self.rr.fetch_add(1, Ordering::Relaxed) % filtered.len();
        let selected = &filtered[idx];
        let scheme = selected
            .metadata
            .get("secure")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        Ok(NacosResolvedTarget {
            base_url: format!(
                "{}://{}:{}",
                if scheme { "https" } else { "http" },
                selected.ip,
                selected.port
            ),
            address: selected.address(),
            stale: false,
        })
    }
}

fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn map_upstream_error(e: UpstreamError) -> NacosApiError {
    match e {
        UpstreamError::Timeout(m) => NacosApiError::new("NACOS_TIMEOUT", m, true),
        UpstreamError::InvalidUrl(m) => NacosApiError::new("NACOS_INVALID_SERVER_ADDR", m, false),
        UpstreamError::Unreachable(m) => NacosApiError::new("NACOS_UNREACHABLE", m, true),
        UpstreamError::ResponseTooLarge => NacosApiError::new(
            "NACOS_UNREACHABLE",
            "Nacos response exceeded size limit",
            true,
        ),
    }
}

fn response_ok(text: &str) -> bool {
    let t = text.trim();
    if t.eq_ignore_ascii_case("ok") || t.eq_ignore_ascii_case("true") {
        return true;
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
        if let Some(code) = v.get("code") {
            return code.as_i64() == Some(0) || code.as_i64() == Some(200);
        }
        return v.get("data").and_then(|d| d.as_bool()) == Some(true);
    }
    false
}

fn is_auth_error_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("token expired")
        || lower.contains("invalid token")
        || lower.contains("authorization")
        || lower.contains("403 forbidden")
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}...", &s[..max])
    }
}

fn backoff_ms(attempts: u32) -> i64 {
    let table = [1000_i64, 2000, 4000, 8000, 16000, 30000];
    let idx = (attempts.saturating_sub(1) as usize).min(table.len() - 1);
    table[idx]
}

#[allow(dead_code)]
fn _m(_: MockproxyrsError, _: UpsertNacosConnectionInput) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_server_addrs() {
        let addrs =
            NacosManager::normalize_server_addrs("http://192.168.5.8:8848, http://host:8848/nacos")
                .unwrap();
        assert_eq!(
            addrs,
            vec!["http://192.168.5.8:8848/nacos", "http://host:8848/nacos"]
        );
        assert!(NacosManager::normalize_server_addrs("http://user:pass@host:8848").is_err());
        assert!(NacosManager::normalize_server_addrs("ftp://host:8848").is_err());
    }

    #[test]
    fn test_backoff_caps_at_30s() {
        assert_eq!(backoff_ms(1), 1000);
        assert_eq!(backoff_ms(5), 16000);
        assert_eq!(backoff_ms(99), 30000);
    }
}
