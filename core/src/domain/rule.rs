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

//! Mock 规则、场景、条件与故障模型

use serde::{Deserialize, Serialize};

use super::response::{Charset, HeaderEntry, MockResponseSpec, MockResponseVariant};

/// HTTP 请求方法
#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash, Default,
)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    #[default]
    All,
    Get,
    Post,
    Put,
    Delete,
    Patch,
    Head,
    Options,
}

impl Method {
    pub fn matches(&self, method: &str) -> bool {
        match self {
            Method::All => true,
            Method::Get => method.eq_ignore_ascii_case("GET"),
            Method::Post => method.eq_ignore_ascii_case("POST"),
            Method::Put => method.eq_ignore_ascii_case("PUT"),
            Method::Delete => method.eq_ignore_ascii_case("DELETE"),
            Method::Patch => method.eq_ignore_ascii_case("PATCH"),
            Method::Head => method.eq_ignore_ascii_case("HEAD"),
            Method::Options => method.eq_ignore_ascii_case("OPTIONS"),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_uppercase().as_str() {
            "ALL" => Some(Method::All),
            "GET" => Some(Method::Get),
            "POST" => Some(Method::Post),
            "PUT" => Some(Method::Put),
            "DELETE" => Some(Method::Delete),
            "PATCH" => Some(Method::Patch),
            "HEAD" => Some(Method::Head),
            "OPTIONS" => Some(Method::Options),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Method::All => "ALL",
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
            Method::Patch => "PATCH",
            Method::Head => "HEAD",
            Method::Options => "OPTIONS",
        }
    }
}

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 规则处理模式（mock / forward / record / mock_and_record；替代已移除的 forward_and_record 字段）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RuleMode {
    #[default]
    Mock,
    Forward,
    Record,
    MockAndRecord,
}

impl std::fmt::Display for RuleMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RuleMode::Mock => f.write_str("mock"),
            RuleMode::Forward => f.write_str("forward"),
            RuleMode::Record => f.write_str("record"),
            RuleMode::MockAndRecord => f.write_str("mock_and_record"),
        }
    }
}

/// 规则来源（供审计/筛选）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum RuleSource {
    #[default]
    Manual,
    Recorded,
    Har,
    OpenApi,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ConditionOp {
    #[default]
    Equals,
    Exists,
}

/// 单个 Header/Query 条件
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldCondition {
    pub name: String,
    #[serde(default)]
    pub op: ConditionOp,
    #[serde(default)]
    pub value: Option<String>,
}

/// 规则匹配条件（全部 AND）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RuleConditions {
    #[serde(default)]
    pub headers: Vec<FieldCondition>,
    #[serde(default)]
    pub query: Vec<FieldCondition>,
}

impl RuleConditions {
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty() && self.query.is_empty()
    }
}

/// 故障注入配置
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum FaultConfig {
    StatusError {
        status: u16,
        #[serde(default)]
        headers: Vec<HeaderEntry>,
        #[serde(default)]
        content_type: Option<String>,
        #[serde(default)]
        charset: Option<Charset>,
        #[serde(default)]
        body: Option<String>,
    },
    Timeout {
        #[serde(default)]
        delay_ms: u64,
    },
    ConnectionReset {
        #[serde(default)]
        delay_ms: u64,
    },
    Malformed {
        status: u16,
        content_type: String,
        body: String,
    },
    Truncated {
        status: u16,
        content_type: String,
        body: String,
        #[serde(default)]
        declared_content_length: u64,
    },
}

impl FaultConfig {
    pub fn kind_str(&self) -> &'static str {
        match self {
            FaultConfig::StatusError { .. } => "status_error",
            FaultConfig::Timeout { .. } => "timeout",
            FaultConfig::ConnectionReset { .. } => "connection_reset",
            FaultConfig::Malformed { .. } => "malformed",
            FaultConfig::Truncated { .. } => "truncated",
        }
    }
}

/// 规则分组（服务内规则的命名容器，只用于组织与展示，不影响匹配优先级）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleGroup {
    pub id: String,
    pub service_id: String,
    /// 分组名称：trim 后为空归一为 None（展示「未命名分组」）
    pub name: Option<String>,
    /// 创建顺序时间戳（毫秒，由仓库插入时分配，单调递增）
    #[serde(default)]
    pub created_at: i64,
}

impl RuleGroup {
    pub fn new(id: String, service_id: String, name: Option<String>) -> Self {
        Self {
            id,
            service_id,
            name: normalize_group_name(name),
            created_at: 0,
        }
    }
}

/// 分组摘要（带规则/启用计数，供列表、事件与 MCP 返回）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleGroupSummary {
    pub id: String,
    pub service_id: String,
    pub name: Option<String>,
    pub created_at: i64,
    pub rule_count: i64,
    pub enabled_count: i64,
}

/// 删除分组的结果（IPC 命令与事件共用同一结构）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleGroupDeleteResult {
    pub group_id: String,
    pub service_id: String,
    pub delete_rules: bool,
    pub rule_ids: Vec<String>,
}

/// 分组名归一：trim 后为空视为未命名（None）
pub fn normalize_group_name(name: Option<String>) -> Option<String> {
    name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Mock 规则
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MockRule {
    pub id: String,
    pub service_id: String,
    #[serde(default)]
    pub scenario_id: String,
    /// 所属规则分组；None 表示未分组（只影响组织与展示，不影响匹配）
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub url_pattern: String,
    #[serde(default)]
    pub is_regex: bool,
    #[serde(default)]
    pub method: Method,
    #[serde(default)]
    pub priority: i32,
    #[serde(default = "super::service::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub mode: RuleMode,
    #[serde(default)]
    pub delay_ms: Option<u64>,
    #[serde(default)]
    pub conditions: RuleConditions,
    #[serde(default)]
    pub fault: Option<FaultConfig>,
    #[serde(default)]
    pub response: MockResponseSpec,
    #[serde(default)]
    pub response_variants: Vec<MockResponseVariant>,
    #[serde(default)]
    pub selected_variant_id: Option<String>,
    #[serde(default)]
    pub source: RuleSource,
    #[serde(default)]
    pub requires_mode_choice: bool,
    /// 旧列：存量行可能为 rowid，新规则为 epoch ms；仅用于确定性决胜
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
    /// 所属服务当前 revision（派生字段，不写库）
    #[serde(default)]
    pub revision: u64,
}

impl MockRule {
    pub fn new(
        id: String,
        service_id: String,
        scenario_id: String,
        url_pattern: String,
        is_regex: bool,
        method: Method,
        enabled: bool,
        mode: RuleMode,
        response: MockResponseSpec,
    ) -> Self {
        let now = super::service::now_ms();
        Self {
            id,
            service_id,
            scenario_id,
            group_id: None,
            name: None,
            url_pattern,
            is_regex,
            method,
            priority: 0,
            enabled,
            mode,
            delay_ms: None,
            conditions: RuleConditions::default(),
            fault: None,
            response,
            response_variants: Vec::new(),
            selected_variant_id: None,
            source: RuleSource::Manual,
            requires_mode_choice: false,
            // 排序键由仓库插入事务分配（单调 created_at），构造时不写实时时钟
            created_at: 0,
            updated_at_ms: now,
            revision: 0,
        }
    }

    /// 当前生效的响应：选中变体存在则用变体，否则默认 response
    pub fn effective_response(&self) -> &MockResponseSpec {
        if let Some(variant_id) = &self.selected_variant_id
            && let Some(variant) = self.response_variants.iter().find(|v| &v.id == variant_id)
        {
            return &variant.response;
        }
        &self.response
    }

    pub fn effective_variant_id(&self) -> Option<&str> {
        self.selected_variant_id
            .as_deref()
            .filter(|id| self.response_variants.iter().any(|v| v.id == *id))
    }

    /// 兼容旧输出：从统一响应模型派生 mockResponse 文本
    pub fn legacy_mock_response(&self) -> String {
        self.response.body.clone()
    }

    pub fn legacy_use_script(&self) -> bool {
        self.response.kind == super::response::ResponseKind::Script
    }

    /// 输出 JSON 并派生只读旧字段（mockResponse/useScript、变体 kind/content）
    pub fn to_dto_json(&self) -> serde_json::Value {
        let mut value = serde_json::to_value(self).unwrap_or(serde_json::Value::Null);
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                "mockResponse".into(),
                serde_json::Value::String(self.response.body.clone()),
            );
            obj.insert(
                "useScript".into(),
                serde_json::Value::Bool(self.legacy_use_script()),
            );
            if let Some(variants) = obj
                .get_mut("responseVariants")
                .and_then(|v| v.as_array_mut())
            {
                for (i, variant) in self.response_variants.iter().enumerate() {
                    if let Some(vo) = variants.get_mut(i).and_then(|v| v.as_object_mut()) {
                        vo.insert(
                            "kind".into(),
                            serde_json::Value::String(variant.response.kind.to_string()),
                        );
                        vo.insert(
                            "content".into(),
                            serde_json::Value::String(variant.response.body.clone()),
                        );
                    }
                }
            }
        }
        value
    }
}

/// 创建规则的输入（Tauri/MCP/控制层共用）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRuleInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub service_id: String,
    #[serde(default)]
    pub scenario_id: Option<String>,
    #[serde(default)]
    pub scenario_name: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url_pattern: String,
    #[serde(default)]
    pub is_regex: Option<bool>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub priority: Option<i32>,
    #[serde(default)]
    pub delay_ms: Option<u64>,
    #[serde(default)]
    pub conditions: Option<RuleConditions>,
    #[serde(default)]
    pub fault: Option<FaultConfig>,
    #[serde(default)]
    pub response: Option<MockResponseSpec>,
    #[serde(default)]
    pub mock_response: Option<String>,
    #[serde(default)]
    pub use_script: Option<bool>,
    #[serde(default)]
    pub source: Option<RuleSource>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

/// 规则局部更新（None=不改；双重 Option 用于区分“未提供”与“置空”）
#[derive(Debug, Clone, Default)]
pub struct RulePatch {
    pub name: Option<Option<String>>,
    pub url_pattern: Option<String>,
    pub is_regex: Option<bool>,
    pub method: Option<Method>,
    pub enabled: Option<bool>,
    pub mode: Option<RuleMode>,
    pub priority: Option<i32>,
    pub scenario_id: Option<String>,
    pub delay_ms: Option<Option<u64>>,
    pub conditions: Option<RuleConditions>,
    pub fault: Option<Option<FaultConfig>>,
    pub response: Option<MockResponseSpec>,
    pub legacy_mock_response: Option<String>,
    pub legacy_use_script: Option<bool>,
    pub source: Option<RuleSource>,
    pub expected_revision: Option<u64>,
    /// 旧字段与新 response 同时出现时由参数层置位 -> RESPONSE_CONFLICT
    pub response_conflict: bool,
    /// 是否显式选择了 mode（用于清除 requires_mode_choice）
    pub mode_explicit: bool,
}

/// 场景
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scenario {
    pub id: String,
    pub service_id: String,
    pub name: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_count: Option<usize>,
    /// 所属服务当前 revision（派生字段，不写库）
    #[serde(default)]
    pub revision: u64,
}

impl Scenario {
    pub fn default_id(service_id: &str) -> String {
        format!("scn:{}:default", service_id)
    }
}

/// 删除场景时对规则的处理策略
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[derive(Default)]
pub enum ScenarioDeletePolicy {
    #[default]
    RejectIfNotEmpty,
    DeleteRules,
    MoveRulesTo {
        target_scenario_id: String,
    },
}

/// 场景删除预览/结果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioDeletePreview {
    pub scenario_id: String,
    pub scenario_name: String,
    pub rule_count: usize,
    pub is_active: bool,
    pub fallback_to_default: bool,
    pub target_scenario_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_method_parse_and_match() {
        for (s, m) in [
            ("ALL", Method::All),
            ("get", Method::Get),
            ("POST", Method::Post),
            ("PUT", Method::Put),
            ("DELETE", Method::Delete),
            ("patch", Method::Patch),
            ("HEAD", Method::Head),
            ("options", Method::Options),
        ] {
            assert_eq!(Method::parse(s), Some(m));
        }
        assert_eq!(Method::parse("TRACE"), None);
        assert!(Method::All.matches("PATCH"));
        assert!(Method::Patch.matches("patch"));
        assert!(!Method::Patch.matches("GET"));
        assert!(Method::Head.matches("HEAD"));
    }

    #[test]
    fn test_effective_response_variant_fallback() {
        let mut rule = MockRule::new(
            "r1".into(),
            "s1".into(),
            "scn:s1:default".into(),
            "/api".into(),
            false,
            Method::Get,
            true,
            RuleMode::Mock,
            MockResponseSpec::legacy_static("default"),
        );
        let mut variant = MockResponseVariant {
            id: "v1".into(),
            rule_id: "r1".into(),
            name: "v".into(),
            response: MockResponseSpec::legacy_static("variant"),
        };
        rule.response_variants.push(variant.clone());
        assert_eq!(rule.effective_response().body, "default");
        rule.selected_variant_id = Some("v1".into());
        assert_eq!(rule.effective_response().body, "variant");
        variant.id = "other".into();
        rule.selected_variant_id = Some("missing".into());
        assert_eq!(rule.effective_response().body, "default");
    }
}
