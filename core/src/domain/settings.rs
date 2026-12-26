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

//! 运行设置与默认值

use serde::{Deserialize, Serialize};

/// 默认 MCP 端口：dev 构建 27121，release 27120（单实例 + dev/release 隔离）
pub const DEFAULT_MCP_PORT: u16 = if cfg!(debug_assertions) { 27121 } else { 27120 };

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LimitsSettings {
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub event_max_body_bytes: usize,
    pub event_max_redaction_bytes: usize,
    pub event_retention_days: u64,
    pub event_max_count: u64,
    pub script_timeout_ms: u64,
    pub script_max_concurrency: usize,
    pub script_queue_timeout_ms: u64,
    pub upstream_connect_timeout_ms: u64,
    pub upstream_read_timeout_ms: u64,
    pub redaction_raw_mode: bool,
    pub redaction_raw_mode_acknowledged: bool,
}

impl Default for LimitsSettings {
    fn default() -> Self {
        Self {
            max_request_bytes: 10 * 1024 * 1024,
            max_response_bytes: 50 * 1024 * 1024,
            event_max_body_bytes: 1024 * 1024,
            event_max_redaction_bytes: 8 * 1024 * 1024,
            event_retention_days: 7,
            event_max_count: 10000,
            script_timeout_ms: 1000,
            script_max_concurrency: 4,
            script_queue_timeout_ms: 1500,
            upstream_connect_timeout_ms: 5000,
            upstream_read_timeout_ms: 30000,
            redaction_raw_mode: false,
            redaction_raw_mode_acknowledged: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BodyRedactionKind {
    JsonPath,
    Regex,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BodyRedactionRule {
    #[serde(default)]
    pub service_id: Option<String>,
    pub kind: BodyRedactionKind,
    pub pattern: String,
    #[serde(default = "default_replacement")]
    pub replacement: String,
}

fn default_replacement() -> String {
    "***".to_string()
}

pub const DEFAULT_SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "x-auth-token",
    "x-access-token",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RedactionSettings {
    pub sensitive_headers: Vec<String>,
    pub body_rules: Vec<BodyRedactionRule>,
    pub raw_mode: bool,
    pub raw_mode_acknowledged: bool,
}

impl Default for RedactionSettings {
    fn default() -> Self {
        Self {
            sensitive_headers: DEFAULT_SENSITIVE_HEADERS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            body_rules: Vec::new(),
            raw_mode: false,
            raw_mode_acknowledged: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ScenarioOverrideSettings {
    pub enabled: bool,
    pub header_name: String,
}

impl Default for ScenarioOverrideSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            header_name: "X-Mock-Scenario".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsView {
    pub limits: LimitsSettings,
    pub redaction: RedactionSettings,
    pub scenario_override: ScenarioOverrideSettings,
    pub mcp_auto_start: bool,
    pub mcp_port: u16,
}

impl Default for AppSettingsView {
    fn default() -> Self {
        Self {
            limits: LimitsSettings::default(),
            redaction: RedactionSettings::default(),
            scenario_override: ScenarioOverrideSettings::default(),
            mcp_auto_start: true,
            mcp_port: DEFAULT_MCP_PORT,
        }
    }
}
