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

//! 控制层输入/输出 DTO

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::domain::{
    CallbackTemplate, Charset, EventStats, FaultConfig, KeyType, MockResponseSpec, NacosAuthMode,
    NacosConnectionView, NacosEnvironment, NacosRegisterConfig, NacosRegistrationState,
    NacosTestResult, RedactionConfig, RuleConditions, ScenarioDeletePolicy, ScenarioDeletePreview,
    UpstreamConfig,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateServiceInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    pub name: String,
    pub listen_addr: String,
    #[serde(default)]
    pub target_url: Option<String>,
    #[serde(default)]
    pub upstream: Option<UpstreamConfig>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub tls_verify: Option<bool>,
    #[serde(default)]
    pub connect_timeout_ms: Option<u64>,
    #[serde(default)]
    pub read_timeout_ms: Option<u64>,
    #[serde(default)]
    pub nacos_register: Option<NacosRegisterConfig>,
    #[serde(default)]
    pub redaction: Option<RedactionConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateServiceInput {
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub listen_addr: Option<String>,
    #[serde(default)]
    pub upstream: Option<UpstreamConfig>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub clear_profile: bool,
    #[serde(default)]
    pub tls_verify: Option<bool>,
    #[serde(default)]
    pub connect_timeout_ms: Option<u64>,
    #[serde(default)]
    pub read_timeout_ms: Option<u64>,
    #[serde(default)]
    pub nacos_register: Option<NacosRegisterConfig>,
    #[serde(default)]
    pub clear_nacos_register: bool,
    #[serde(default)]
    pub redaction: Option<RedactionConfig>,
    #[serde(default)]
    pub clear_redaction: bool,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddVariantInput {
    pub rule_id: String,
    pub name: String,
    #[serde(default)]
    pub response: Option<MockResponseSpec>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub activate: bool,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateVariantInput {
    #[serde(default)]
    pub rule_id: Option<String>,
    pub response_variant_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub response: Option<MockResponseSpec>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateScenarioInput {
    pub service_id: String,
    pub name: String,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteScenarioInput {
    pub scenario_id: String,
    #[serde(default)]
    pub policy: ScenarioDeletePolicy,
    #[serde(default)]
    pub activate_default: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

impl Default for DeleteScenarioInput {
    fn default() -> Self {
        Self {
            scenario_id: String::new(),
            policy: ScenarioDeletePolicy::RejectIfNotEmpty,
            activate_default: false,
            dry_run: false,
            expected_revision: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteScenarioResult {
    pub deleted: bool,
    pub scenario_id: String,
    pub deleted_rules: usize,
    pub moved_rules: usize,
    pub fallback_to_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<ScenarioDeletePreview>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneScenarioInput {
    pub source_scenario_id: String,
    pub name: String,
    #[serde(default = "crate::domain::service::default_true")]
    pub include_rules: bool,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum EventRuleTarget {
    NewRule {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        url_pattern: Option<String>,
        #[serde(default)]
        method: Option<String>,
        #[serde(default)]
        priority: Option<i32>,
    },
    Variant {
        rule_id: String,
        #[serde(default)]
        variant_name: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventToRuleInput {
    pub event_id: String,
    #[serde(default)]
    pub service_id: Option<String>,
    #[serde(default)]
    pub scenario_id: Option<String>,
    pub target: EventRuleTarget,
    #[serde(default)]
    pub confirm_truncated: bool,
    #[serde(default)]
    pub apply: bool,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleConversionPreview {
    pub event_id: String,
    pub response: MockResponseSpec,
    #[serde(default)]
    pub rule_draft: Option<serde_json::Value>,
    pub warnings: Vec<String>,
    pub applied: bool,
    #[serde(default)]
    pub rule: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRuleRequest {
    pub input: crate::domain::CreateRuleInput,
}

/// 创建/更新规则内部构造用（由 MCP/Tauri 传入）
#[derive(Debug, Clone, Default)]
pub struct RuleFields {
    pub scenario_id: Option<String>,
    pub scenario_name: Option<String>,
    /// 创建时归属的分组 ID（仅 create_rule 使用；update_rule 不触碰分组归属）
    pub group_id: Option<String>,
    pub name: Option<Option<String>>,
    pub url_pattern: Option<String>,
    pub is_regex: Option<bool>,
    pub method: Option<String>,
    pub enabled: Option<bool>,
    pub mode: Option<String>,
    pub priority: Option<i32>,
    pub delay_ms: Option<Option<u64>>,
    pub conditions: Option<RuleConditions>,
    pub fault: Option<Option<FaultConfig>>,
    pub response: Option<MockResponseSpec>,
    pub mock_response: Option<String>,
    pub use_script: Option<bool>,
    pub source: Option<String>,
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceView {
    #[serde(flatten)]
    pub detail: crate::domain::MockServiceDetail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioActivateResult {
    pub service_id: String,
    pub active_scenario_id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatusView {
    pub version: String,
    pub data_dir: String,
    pub services_total: usize,
    pub services_running: usize,
    pub nacos_registrations: usize,
    pub events: EventStats,
    pub mcp: McpStatusView,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpStatusView {
    pub running: bool,
    pub port: Option<u16>,
    pub url: Option<String>,
    pub auto_start: bool,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub tool_count: usize,
}

// ==================== 导入导出 ====================

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ImportFormat {
    #[default]
    Yaml,
    Json,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportScope {
    /// "all" | "service" | "profile"
    #[serde(default = "default_scope_kind")]
    pub kind: String,
    #[serde(default)]
    pub id: Option<String>,
}

fn default_scope_kind() -> String {
    "all".to_string()
}

impl Default for ExportScope {
    fn default() -> Self {
        Self {
            kind: "all".into(),
            id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub schema_version: u32,
    pub format: ImportFormat,
    pub content: String,
    pub warnings: Vec<ImportIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportConfigInput {
    #[serde(default)]
    pub format: ImportFormat,
    pub content: String,
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default)]
    pub prune: bool,
}

fn default_true() -> bool {
    true
}

impl Default for ImportConfigInput {
    fn default() -> Self {
        Self {
            format: ImportFormat::Yaml,
            content: String::new(),
            dry_run: true,
            prune: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportIssue {
    pub severity: String,
    pub code: String,
    pub path: String,
    pub message: String,
}

impl ImportIssue {
    pub fn warning(code: &str, path: &str, message: impl Into<String>) -> Self {
        Self {
            severity: "warning".into(),
            code: code.into(),
            path: path.into(),
            message: message.into(),
        }
    }
    pub fn error(code: &str, path: &str, message: impl Into<String>) -> Self {
        Self {
            severity: "error".into(),
            code: code.into(),
            path: path.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportAction {
    pub action: String,
    pub entity: String,
    pub path: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlan {
    pub actions: Vec<ImportAction>,
    pub warnings: Vec<ImportIssue>,
    pub errors: Vec<ImportIssue>,
    #[serde(default)]
    pub password_required: bool,
    #[serde(default)]
    pub key_ref_secret_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportApplyResult {
    pub services_created: usize,
    pub services_updated: usize,
    pub scenarios_upserted: usize,
    pub rules_created: usize,
    pub rules_updated: usize,
    pub variants_upserted: usize,
    pub profiles_upserted: usize,
    pub connections_upserted: usize,
    pub pruned_rules: usize,
    pub pruned_variants: usize,
    pub affected_services: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub dry_run: bool,
    pub plan: ImportPlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<ImportApplyResult>,
    pub warnings: Vec<ImportIssue>,
    pub errors: Vec<ImportIssue>,
}

// ==================== Profile / KeyRef ====================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertProfileInput {
    #[serde(default)]
    pub id: Option<String>,
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default_charset: Option<Charset>,
    #[serde(default)]
    pub callbacks: Option<Vec<CallbackTemplate>>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyMaterialInput {
    pub format: String,
    pub value: String,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertKeyRefInput {
    #[serde(default)]
    pub id: Option<String>,
    pub profile_id: String,
    pub name: String,
    pub key_type: String,
    #[serde(default)]
    pub algorithm_hint: Option<String>,
    #[serde(default)]
    pub material: Option<KeyMaterialInput>,
    #[serde(default)]
    pub replace: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KeyRefView {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub key_type: KeyType,
    #[serde(default)]
    pub algorithm_hint: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    pub algorithm_support: Vec<String>,
    pub secret_present: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BankProfileView {
    pub id: String,
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub default_charset: Charset,
    pub callbacks: Vec<CallbackTemplate>,
    pub key_refs: Vec<KeyRefView>,
    #[serde(default)]
    pub services_using: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestKeyRefInput {
    pub key_ref_id: String,
    pub algorithm: String,
    #[serde(default)]
    pub data: String,
    #[serde(default)]
    pub data_encoding: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub signature_encoding: Option<String>,
    #[serde(default)]
    pub iv: Option<String>,
    #[serde(default)]
    pub iv_encoding: Option<String>,
    #[serde(default)]
    pub output_encoding: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyTestResult {
    pub ok: bool,
    #[serde(default)]
    pub verified: Option<bool>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerCallbackInput {
    pub profile_id: String,
    pub callback_id: String,
    #[serde(default)]
    pub context: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallbackResult {
    pub ok: bool,
    #[serde(default)]
    pub status: Option<u16>,
    pub duration_ms: u64,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

// ==================== Nacos ====================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertNacosConnectionInput {
    #[serde(default)]
    pub id: Option<String>,
    pub key: String,
    pub name: String,
    pub server_addr: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub environment: Option<NacosEnvironment>,
    #[serde(default)]
    pub auth_mode: Option<NacosAuthMode>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub password_env: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub access_token_env: Option<String>,
    #[serde(default)]
    pub tls_verify: Option<bool>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NacosStatusResponse {
    pub connections: Vec<NacosConnectionView>,
    pub registrations: BTreeMap<String, NacosRegistrationState>,
    #[serde(default)]
    pub test: Option<NacosTestResult>,
}

pub use crate::domain::{AppSettingsView, EventFilter, EventPage, EventQuery, RequestEvent};
pub use crate::domain::{MockRule as RuleView, Scenario as ScenarioView};
