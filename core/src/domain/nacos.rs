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

//! Nacos 连接、注册与发现模型（NAC-01~07）

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum NacosEnvironment {
    Dev,
    Test,
    Prod,
    #[default]
    Unknown,
}

impl NacosEnvironment {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Test => "test",
            Self::Prod => "prod",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NacosAuthMode {
    #[default]
    None,
    UsernamePassword,
    AccessToken,
}

impl NacosAuthMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::UsernamePassword => "username_password",
            Self::AccessToken => "access_token",
        }
    }
}

/// Nacos 连接配置（凭证本体不落库，只存 secret 引用/env 名）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NacosConnection {
    pub id: String,
    pub key: String,
    pub name: String,
    /// 一个或多个 Nacos 地址，逗号分隔；支持 http://host:8848 或 http://host:8848/nacos
    pub server_addr: String,
    #[serde(default = "default_namespace")]
    pub namespace: String,
    #[serde(default = "default_group")]
    pub group_name: String,
    #[serde(default)]
    pub environment: NacosEnvironment,
    #[serde(default)]
    pub auth_mode: NacosAuthMode,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password_secret_ref: Option<String>,
    #[serde(default)]
    pub password_env: Option<String>,
    #[serde(default)]
    pub access_token_secret_ref: Option<String>,
    #[serde(default)]
    pub access_token_env: Option<String>,
    #[serde(default = "super::service::default_true")]
    pub tls_verify: bool,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_namespace() -> String {
    "public".to_string()
}
fn default_group() -> String {
    "DEFAULT_GROUP".to_string()
}
fn default_timeout_ms() -> u64 {
    3000
}

impl NacosConnection {
    pub fn new(id: String, key: String, name: String, server_addr: String) -> Self {
        let now = super::service::now_ms();
        Self {
            id,
            key,
            name,
            server_addr,
            namespace: default_namespace(),
            group_name: default_group(),
            environment: NacosEnvironment::Unknown,
            auth_mode: NacosAuthMode::None,
            username: None,
            password_secret_ref: None,
            password_env: None,
            access_token_secret_ref: None,
            access_token_env: None,
            tls_verify: true,
            timeout_ms: default_timeout_ms(),
            created_at_ms: now,
            updated_at_ms: now,
        }
    }
}

/// Nacos 连接视图（不含任何秘密）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NacosConnectionView {
    pub id: String,
    pub key: String,
    pub name: String,
    pub server_addr: String,
    pub namespace: String,
    pub group_name: String,
    pub environment: NacosEnvironment,
    pub auth_mode: NacosAuthMode,
    pub username: Option<String>,
    pub has_password: bool,
    pub password_env: Option<String>,
    pub access_token_env: Option<String>,
    pub tls_verify: bool,
    pub timeout_ms: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl NacosConnectionView {
    pub fn from_conn(conn: &NacosConnection, has_password: bool) -> Self {
        Self {
            id: conn.id.clone(),
            key: conn.key.clone(),
            name: conn.name.clone(),
            server_addr: conn.server_addr.clone(),
            namespace: conn.namespace.clone(),
            group_name: conn.group_name.clone(),
            environment: conn.environment,
            auth_mode: conn.auth_mode,
            username: conn.username.clone(),
            has_password,
            password_env: conn.password_env.clone(),
            access_token_env: conn.access_token_env.clone(),
            tls_verify: conn.tls_verify,
            timeout_ms: conn.timeout_ms,
            created_at_ms: conn.created_at_ms,
            updated_at_ms: conn.updated_at_ms,
        }
    }
}

/// 注册目标快照
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RegisterTarget {
    pub connection_id: String,
    pub service_name: String,
    pub namespace: String,
    pub group: String,
    pub ip: String,
    pub port: u16,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

/// Nacos 注册状态机对外视图
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[derive(Default)]
pub enum NacosRegistrationState {
    #[default]
    Disabled,
    Pending {
        #[serde(default)]
        target: Option<RegisterTarget>,
    },
    Registering {
        target: RegisterTarget,
    },
    Registered {
        target: RegisterTarget,
        registered_at_ms: i64,
        last_heartbeat_ok_ms: i64,
        #[serde(default)]
        heartbeat_degraded: bool,
    },
    Retrying {
        target: RegisterTarget,
        attempts: u32,
        next_retry_at_ms: i64,
        last_error: String,
    },
    Deregistering {
        target: RegisterTarget,
    },
    Error {
        #[serde(default)]
        target: Option<RegisterTarget>,
        code: String,
        message: String,
    },
}

/// Nacos 发现实例
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NacosInstance {
    pub ip: String,
    pub port: u16,
    #[serde(default = "default_weight")]
    pub weight: f64,
    #[serde(default = "super::service::default_true")]
    pub healthy: bool,
    #[serde(default = "super::service::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

fn default_weight() -> f64 {
    1.0
}

impl NacosInstance {
    pub fn address(&self) -> String {
        format!("{}:{}", self.ip, self.port)
    }

    pub fn is_mockproxy(&self) -> bool {
        self.metadata
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("mockproxy"))
            .map(|(_, v)| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NacosTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct NacosStatusView {
    pub connections: Vec<NacosConnectionView>,
    pub registrations: BTreeMap<String, NacosRegistrationState>,
}
