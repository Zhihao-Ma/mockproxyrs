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

//! Mock 服务、上游与脱敏配置模型

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::nacos::NacosRegistrationState;

pub fn default_true() -> bool {
    true
}
pub fn default_connect_timeout_ms() -> u64 {
    5000
}
pub fn default_read_timeout_ms() -> u64 {
    30000
}
pub fn default_cache_ttl_ms() -> u64 {
    5000
}

/// 上游配置：无上游 / 固定 URL / Nacos 发现
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum UpstreamConfig {
    #[default]
    None,
    Fixed {
        url: String,
    },
    Nacos {
        connection_id: String,
        service_name: String,
        #[serde(default)]
        namespace: Option<String>,
        #[serde(default)]
        group: Option<String>,
        #[serde(default = "default_true")]
        healthy_only: bool,
        #[serde(default = "default_cache_ttl_ms")]
        cache_ttl_ms: u64,
    },
}

impl UpstreamConfig {
    /// 旧 DTO 兼容的固定目标地址（非固定上游返回空串）
    pub fn legacy_target_url(&self) -> String {
        match self {
            UpstreamConfig::Fixed { url } => url.clone(),
            _ => String::new(),
        }
    }

    pub fn kind_str(&self) -> &'static str {
        match self {
            UpstreamConfig::None => "none",
            UpstreamConfig::Fixed { .. } => "fixed",
            UpstreamConfig::Nacos { .. } => "nacos",
        }
    }
}

/// Nacos 注册配置（默认关闭）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct NacosRegisterConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub connection_id: String,
    #[serde(default)]
    pub service_name: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub advertise_ip: String,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    #[serde(default)]
    pub allow_shared_target: bool,
}

/// 按服务覆盖的脱敏配置（None 字段回退全局）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RedactionConfig {
    #[serde(default)]
    pub headers: Option<Vec<String>>,
    #[serde(default)]
    pub body_json_paths: Vec<String>,
    #[serde(default)]
    pub body_regexes: Vec<String>,
    #[serde(default)]
    pub raw_mode: Option<bool>,
}

/// Mock 服务配置（持久化）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MockService {
    pub id: String,
    /// 稳定业务键（YAML/Git/控制层引用），全局唯一
    pub key: String,
    pub name: String,
    /// 监听地址，如 "127.0.0.1:8080"
    pub listen_addr: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub upstream: UpstreamConfig,
    #[serde(default = "default_true")]
    pub tls_verify: bool,
    #[serde(default = "default_connect_timeout_ms")]
    pub connect_timeout_ms: u64,
    #[serde(default = "default_read_timeout_ms")]
    pub read_timeout_ms: u64,
    #[serde(default)]
    pub nacos_register: Option<NacosRegisterConfig>,
    #[serde(default)]
    pub redaction: Option<RedactionConfig>,
    /// 服务级写版本（任何服务/规则/场景/变体变更 +1，用于并发 CAS）
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl MockService {
    pub fn new(id: String, name: String, listen_addr: String, target_url: String) -> Self {
        let upstream = if target_url.trim().is_empty() {
            UpstreamConfig::None
        } else {
            UpstreamConfig::Fixed { url: target_url }
        };
        let key = default_service_key(&id, &name);
        let now = now_ms();
        Self {
            id,
            key,
            name,
            listen_addr,
            profile_id: None,
            upstream,
            tls_verify: true,
            connect_timeout_ms: default_connect_timeout_ms(),
            read_timeout_ms: default_read_timeout_ms(),
            nacos_register: None,
            redaction: None,
            revision: 0,
            created_at_ms: now,
            updated_at_ms: now,
        }
    }

    pub fn new_with_key(
        id: String,
        key: String,
        name: String,
        listen_addr: String,
        upstream: UpstreamConfig,
    ) -> Self {
        let now = now_ms();
        Self {
            id,
            key,
            name,
            listen_addr,
            profile_id: None,
            upstream,
            tls_verify: true,
            connect_timeout_ms: default_connect_timeout_ms(),
            read_timeout_ms: default_read_timeout_ms(),
            nacos_register: None,
            redaction: None,
            revision: 0,
            created_at_ms: now,
            updated_at_ms: now,
        }
    }

    pub fn legacy_target_url(&self) -> String {
        self.upstream.legacy_target_url()
    }
}

/// 生成默认服务 key：优先从 name 派生 slug（仅 ASCII 字母数字），否则 svc-<id 前 8 位>
pub fn default_service_key(id: &str, name: &str) -> String {
    let slug: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-').to_string();
    if slug.len() >= 2 && slug.len() <= 48 {
        slug
    } else {
        format!("svc-{}", id.chars().take(8).collect::<String>())
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 服务运行状态
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ServiceState {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Error,
}

impl std::fmt::Display for ServiceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceState::Stopped => f.write_str("stopped"),
            ServiceState::Starting => f.write_str("starting"),
            ServiceState::Running => f.write_str("running"),
            ServiceState::Stopping => f.write_str("stopping"),
            ServiceState::Error => f.write_str("error"),
        }
    }
}

/// Mock 服务详情（包含运行状态与 Nacos 注册状态）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MockServiceDetail {
    pub id: String,
    pub key: String,
    pub name: String,
    pub listen_addr: String,
    /// 兼容旧前端的派生字段：仅 upstream=fixed 时为 URL
    pub target_url: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub upstream: UpstreamConfig,
    #[serde(default = "default_true")]
    pub tls_verify: bool,
    #[serde(default = "default_connect_timeout_ms")]
    pub connect_timeout_ms: u64,
    #[serde(default = "default_read_timeout_ms")]
    pub read_timeout_ms: u64,
    #[serde(default)]
    pub nacos_register: Option<NacosRegisterConfig>,
    #[serde(default)]
    pub redaction: Option<RedactionConfig>,
    #[serde(default)]
    pub revision: u64,
    pub running: bool,
    #[serde(default)]
    pub state: ServiceState,
    #[serde(default)]
    pub bound_addr: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub nacos_registration: Option<NacosRegistrationState>,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl MockServiceDetail {
    pub fn from_service(service: MockService, running: bool) -> Self {
        Self {
            target_url: service.legacy_target_url(),
            id: service.id,
            key: service.key,
            name: service.name,
            listen_addr: service.listen_addr,
            profile_id: service.profile_id,
            upstream: service.upstream,
            tls_verify: service.tls_verify,
            connect_timeout_ms: service.connect_timeout_ms,
            read_timeout_ms: service.read_timeout_ms,
            nacos_register: service.nacos_register,
            redaction: service.redaction,
            revision: service.revision,
            running,
            state: if running {
                ServiceState::Running
            } else {
                ServiceState::Stopped
            },
            bound_addr: None,
            last_error: None,
            nacos_registration: None,
            created_at_ms: service.created_at_ms,
            updated_at_ms: service.updated_at_ms,
        }
    }
}

// 兼容旧导出名
pub use crate::domain::response::MockResponseVariant;
