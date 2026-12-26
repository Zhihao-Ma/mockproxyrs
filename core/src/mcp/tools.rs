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

//! MCP 工具定义与分发（薄适配：只做参数解析/校验/DTO 转换，不直接写 repository）

use std::collections::BTreeMap;
use std::sync::Weak;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::control::error::ControlError;
use crate::control::service::ControlService;
use crate::control::settings::SettingsPatch;
use crate::control::types::*;
use crate::domain::*;

use super::protocol::INVALID_PARAMS;

#[derive(Debug, Clone)]
pub enum CallError {
    Protocol(i64, String),
    Business(ControlError),
}

impl From<ControlError> for CallError {
    fn from(e: ControlError) -> Self {
        CallError::Business(e)
    }
}

impl CallError {
    pub fn protocol(message: impl Into<String>) -> Self {
        CallError::Protocol(INVALID_PARAMS, message.into())
    }
}

pub type CallResult<T> = Result<T, CallError>;

pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub allowed: &'static [&'static str],
    pub required: &'static [&'static str],
}

const TOOL_DEFS: &[ToolDef] = &[
    ToolDef {
        name: "list_services",
        description: "列出全部 Mock 服务（含运行状态、revision、Nacos 注册状态）",
        allowed: &[],
        required: &[],
    },
    ToolDef {
        name: "get_service",
        description: "获取单个服务视图",
        allowed: &["service_id"],
        required: &["service_id"],
    },
    ToolDef {
        name: "create_service",
        description: "创建 Mock 服务（key 指定 Nacos 服务名并写入上游/注册配置）",
        allowed: &[
            "id",
            "key",
            "name",
            "listen_addr",
            "upstream",
            "target_url",
            "profile_id",
            "redaction",
            "tls_verify",
            "connect_timeout_ms",
            "read_timeout_ms",
            "nacos_register",
        ],
        required: &["listen_addr"],
    },
    ToolDef {
        name: "update_service",
        description: "更新服务配置（运行中可热更新；listen_addr 变更会重启）",
        allowed: &[
            "service_id",
            "key",
            "name",
            "listen_addr",
            "upstream",
            "profile_id",
            "clear_profile",
            "tls_verify",
            "connect_timeout_ms",
            "read_timeout_ms",
            "nacos_register",
            "clear_nacos_register",
            "redaction",
            "clear_redaction",
            "expected_revision",
        ],
        required: &["service_id"],
    },
    ToolDef {
        name: "delete_service",
        description: "删除服务（运行中先停止并注销 Nacos）",
        allowed: &["service_id", "expected_revision"],
        required: &["service_id"],
    },
    ToolDef {
        name: "start_service",
        description: "启动服务监听",
        allowed: &["service_id"],
        required: &["service_id"],
    },
    ToolDef {
        name: "stop_service",
        description: "停止服务（先注销 Nacos 再释放端口）",
        allowed: &["service_id"],
        required: &["service_id"],
    },
    ToolDef {
        name: "restart_service",
        description: "重启服务：停止（注销+释放端口）→ 重新绑定端口 → 重新注册 Nacos",
        allowed: &["service_id", "expected_revision"],
        required: &["service_id"],
    },
    ToolDef {
        name: "list_rules",
        description: "列出服务的全部规则（含 canonical response 与派生 mockResponse/useScript）",
        allowed: &["service_id"],
        required: &["service_id"],
    },
    ToolDef {
        name: "get_rule",
        description: "获取规则详情",
        allowed: &["rule_id"],
        required: &["rule_id"],
    },
    ToolDef {
        name: "create_rule",
        description: "创建规则；response 与旧 mock_response/use_script 互斥；forward_and_record 已移除请用 mode；groupId 仅创建时生效",
        allowed: &[
            "service_id",
            "scenario_id",
            "scenario_name",
            "group_id",
            "name",
            "url_pattern",
            "is_regex",
            "method",
            "enabled",
            "mode",
            "priority",
            "delay_ms",
            "conditions",
            "fault",
            "response",
            "mock_response",
            "use_script",
            "source",
            "expected_revision",
        ],
        required: &["service_id", "url_pattern"],
    },
    ToolDef {
        name: "update_rule",
        description: "局部更新规则；response 为全量替换，旧字段仅改对应槽位；不改变分组归属（用 set_rule_group）",
        allowed: &[
            "rule_id",
            "scenario_id",
            "scenario_name",
            "name",
            "url_pattern",
            "is_regex",
            "method",
            "enabled",
            "mode",
            "priority",
            "delay_ms",
            "conditions",
            "fault",
            "response",
            "mock_response",
            "use_script",
            "source",
            "expected_revision",
        ],
        required: &["rule_id"],
    },
    ToolDef {
        name: "set_rule_enabled",
        description: "启用/禁用规则（禁用规则不参与匹配；迁移规则启用前必须先选 mode）",
        allowed: &["rule_id", "enabled", "expected_revision"],
        required: &["rule_id", "enabled"],
    },
    ToolDef {
        name: "set_rule_mode",
        description: "设置规则模式 mock|forward|record|mock_and_record（清除迁移标记）",
        allowed: &["rule_id", "mode", "expected_revision"],
        required: &["rule_id", "mode"],
    },
    ToolDef {
        name: "set_rule_fault",
        description: "设置/清除故障注入（status_error|timeout|connection_reset）",
        allowed: &["rule_id", "fault", "expected_revision"],
        required: &["rule_id", "fault"],
    },
    ToolDef {
        name: "delete_rule",
        description: "删除规则",
        allowed: &["rule_id", "expected_revision"],
        required: &["rule_id"],
    },
    ToolDef {
        name: "list_rule_groups",
        description: "列出服务内规则分组摘要（含 ruleCount/enabledCount），按创建时间倒序；服务不存在返回空数组",
        allowed: &["service_id"],
        required: &["service_id"],
    },
    ToolDef {
        name: "create_rule_group",
        description: "在服务下新建规则分组（name 可空，空白归一为未命名），返回分组摘要",
        allowed: &["service_id", "name"],
        required: &["service_id"],
    },
    ToolDef {
        name: "rename_rule_group",
        description: "重命名规则分组；name 必填，null 或空字符串表示清除为未命名分组",
        allowed: &["group_id", "name"],
        required: &["group_id", "name"],
    },
    ToolDef {
        name: "delete_rule_group",
        description: "删除规则分组；delete_rules 默认 false：组内规则移至未分组；true：同时删除组内全部规则",
        allowed: &["group_id", "delete_rules"],
        required: &["group_id"],
    },
    ToolDef {
        name: "set_rule_group",
        description: "修改规则归属分组；group_id 必填，传 null 表示移出分组（未分组）",
        allowed: &["rule_id", "group_id"],
        required: &["rule_id", "group_id"],
    },
    ToolDef {
        name: "set_rule_group_enabled",
        description: "批量启用或禁用分组内全部规则，返回 { ok, groupId, serviceId, enabled, ruleIds }",
        allowed: &["group_id", "enabled"],
        required: &["group_id", "enabled"],
    },
    ToolDef {
        name: "set_service_rules_enabled",
        description: "批量启用或禁用服务内全部规则（不受页面筛选影响），返回 { ok, serviceId, enabled, ruleIds }",
        allowed: &["service_id", "enabled"],
        required: &["service_id", "enabled"],
    },
    ToolDef {
        name: "list_rule_conflicts",
        description: "分析服务内已启用规则冲突（同场景+同条件指纹内；C1/C2 必报，C4 精确遮挡正则为 info），含参与规则明细、scenarioId、conditional 与 winRuleId",
        allowed: &["service_id"],
        required: &["service_id"],
    },
    ToolDef {
        name: "list_response_variants",
        description: "列出响应变体（canonical response + 派生 kind/content + revision）",
        allowed: &["rule_id"],
        required: &["rule_id"],
    },
    ToolDef {
        name: "add_response_variant",
        description: "添加响应变体（response 与 content/kind 互斥）",
        allowed: &[
            "rule_id",
            "name",
            "response",
            "content",
            "kind",
            "activate",
            "expected_revision",
        ],
        required: &["rule_id", "name"],
    },
    ToolDef {
        name: "rename_response_variant",
        description: "重命名响应变体",
        allowed: &[
            "response_variant_id",
            "rule_id",
            "name",
            "expected_revision",
        ],
        required: &["response_variant_id", "name"],
    },
    ToolDef {
        name: "update_response_variant",
        description: "更新响应变体：response 全量替换；仅 content 只改 body 保留原 kind；仅 kind 只改类型",
        allowed: &[
            "response_variant_id",
            "rule_id",
            "name",
            "response",
            "content",
            "kind",
            "expected_revision",
        ],
        required: &["response_variant_id"],
    },
    ToolDef {
        name: "select_response_variant",
        description: "选择规则当前生效的响应变体（response_variant_id=null 清除）",
        allowed: &[
            "rule_id",
            "response_variant_id",
            "variant_id",
            "expected_revision",
        ],
        required: &["rule_id"],
    },
    ToolDef {
        name: "delete_response_variant",
        description: "删除响应变体",
        allowed: &["response_variant_id", "rule_id", "expected_revision"],
        required: &["response_variant_id"],
    },
    ToolDef {
        name: "list_scenarios",
        description: "列出服务场景（含 isActive/isDefault/ruleCount/revision）",
        allowed: &["service_id"],
        required: &["service_id"],
    },
    ToolDef {
        name: "create_scenario",
        description: "创建场景",
        allowed: &["service_id", "name", "expected_revision"],
        required: &["service_id", "name"],
    },
    ToolDef {
        name: "rename_scenario",
        description: "重命名场景（default 不可改）",
        allowed: &["scenario_id", "name", "expected_revision"],
        required: &["scenario_id", "name"],
    },
    ToolDef {
        name: "delete_scenario",
        description: "删除场景（支持 reject/delete/move 策略与 dry_run 预览）",
        allowed: &[
            "scenario_id",
            "rule_policy",
            "target_scenario_id",
            "activate_default",
            "dry_run",
            "expected_revision",
        ],
        required: &["scenario_id"],
    },
    ToolDef {
        name: "activate_scenario",
        description: "激活场景（同一服务唯一 active）",
        allowed: &["service_id", "scenario_id", "expected_revision"],
        required: &["service_id", "scenario_id"],
    },
    ToolDef {
        name: "clone_scenario",
        description: "深复制场景及其规则/变体（重映射 selectedVariantId）",
        allowed: &[
            "source_scenario_id",
            "name",
            "include_rules",
            "expected_revision",
        ],
        required: &["source_scenario_id", "name"],
    },
    ToolDef {
        name: "query_events",
        description: "查询请求事件（始终安全投影：raw body 不返回、敏感头掩码）",
        allowed: &[
            "service_id",
            "rule_id",
            "mode",
            "status",
            "is_recording",
            "direction",
            "unmatched_reason",
            "from_ms",
            "to_ms",
            "cursor",
            "limit",
        ],
        required: &[],
    },
    ToolDef {
        name: "count_events",
        description: "按过滤条件计数事件（与 query_events 共享过滤，mode=none 匹配 mode IS NULL）",
        allowed: &[
            "service_id",
            "rule_id",
            "mode",
            "status",
            "is_recording",
            "direction",
            "unmatched_reason",
            "from_ms",
            "to_ms",
        ],
        required: &[],
    },
    ToolDef {
        name: "get_event",
        description: "获取单个事件（安全投影）",
        allowed: &["event_id"],
        required: &["event_id"],
    },
    ToolDef {
        name: "clear_events",
        description: "清空事件（需 all:true 或至少一个过滤条件）",
        allowed: &[
            "service_id",
            "rule_id",
            "mode",
            "status",
            "is_recording",
            "direction",
            "unmatched_reason",
            "from_ms",
            "to_ms",
            "all",
        ],
        required: &[],
    },
    ToolDef {
        name: "export_events",
        description: "导出事件 JSON envelope（始终安全投影）",
        allowed: &[
            "service_id",
            "rule_id",
            "mode",
            "status",
            "is_recording",
            "direction",
            "unmatched_reason",
            "from_ms",
            "to_ms",
            "limit",
            "cursor",
        ],
        required: &[],
    },
    ToolDef {
        name: "convert_event_to_rule",
        description: "把录制事件转为规则或应用到变体（保留 charset/encoding 与重复头）",
        allowed: &[
            "event_id",
            "apply",
            "service_id",
            "scenario_id",
            "target",
            "confirm_truncated",
            "expected_revision",
        ],
        required: &["event_id", "target"],
    },
    ToolDef {
        name: "export_config",
        description: "导出 YAML/JSON 配置（含 secret 扫描与敏感头脱敏警告）",
        allowed: &["scope", "id", "format"],
        required: &[],
    },
    ToolDef {
        name: "import_config",
        description: "导入 YAML/JSON 配置（dry_run 默认 true；原子 apply）",
        allowed: &["format", "content", "dry_run", "prune"],
        required: &["content"],
    },
    ToolDef {
        name: "import_har",
        description: "导入 HAR（P1）",
        allowed: &["content", "service_id", "scenario_id", "dry_run"],
        required: &["content", "service_id"],
    },
    ToolDef {
        name: "list_nacos_connections",
        description: "列出 Nacos 连接（无密码/token）",
        allowed: &[],
        required: &[],
    },
    ToolDef {
        name: "upsert_nacos_connection",
        description: "新建/更新 Nacos 连接（凭证只写不回显；secretRef 与 env 互斥）",
        allowed: &[
            "id",
            "key",
            "name",
            "server_addr",
            "namespace",
            "group_name",
            "environment",
            "auth_mode",
            "username",
            "password",
            "password_env",
            "access_token",
            "access_token_env",
            "tls_verify",
            "timeout_ms",
        ],
        required: &["key", "name", "server_addr"],
    },
    ToolDef {
        name: "delete_nacos_connection",
        description: "删除 Nacos 连接（被服务引用时拒绝）",
        allowed: &["connection_id"],
        required: &["connection_id"],
    },
    ToolDef {
        name: "test_nacos_connection",
        description: "测试 Nacos 连接（只读探活）",
        allowed: &["connection_id"],
        required: &["connection_id"],
    },
    ToolDef {
        name: "get_nacos_status",
        description: "查看 Nacos 连接与注册状态",
        allowed: &["service_id"],
        required: &[],
    },
    ToolDef {
        name: "retry_nacos_registration",
        description: "重试 Nacos 注册",
        allowed: &["service_id"],
        required: &["service_id"],
    },
    ToolDef {
        name: "list_profiles",
        description: "列出银行 Profile 与 KeyRef 元数据（无 secret）",
        allowed: &[],
        required: &[],
    },
    ToolDef {
        name: "upsert_profile",
        description: "新建/更新 Profile",
        allowed: &[
            "id",
            "key",
            "name",
            "description",
            "default_charset",
            "callbacks",
        ],
        required: &["key", "name"],
    },
    ToolDef {
        name: "delete_profile",
        description: "删除 Profile（force=true 解除服务绑定）",
        allowed: &["profile_id", "force"],
        required: &["profile_id"],
    },
    ToolDef {
        name: "list_key_refs",
        description: "列出 Profile 的 KeyRef 元数据",
        allowed: &["profile_id"],
        required: &["profile_id"],
    },
    ToolDef {
        name: "upsert_key_ref",
        description: "新建/替换 KeyRef（material 只写不回显，支持 pem/pem_public/pkcs12/raw_*）",
        allowed: &[
            "id",
            "profile_id",
            "name",
            "key_type",
            "algorithm_hint",
            "material",
            "replace",
        ],
        required: &["profile_id", "name", "key_type"],
    },
    ToolDef {
        name: "delete_key_ref",
        description: "删除 KeyRef 及其 secret",
        allowed: &["key_ref_id"],
        required: &["key_ref_id"],
    },
    ToolDef {
        name: "test_key_ref",
        description: "测试 KeyRef（签名/验签/加解密/摘要，不返回私钥）",
        allowed: &[
            "key_ref_id",
            "algorithm",
            "data",
            "data_encoding",
            "signature",
            "signature_encoding",
            "iv",
            "iv_encoding",
            "output_encoding",
        ],
        required: &["key_ref_id", "algorithm"],
    },
    ToolDef {
        name: "trigger_callback",
        description: "手动触发 Profile 回调模板（P1）",
        allowed: &["profile_id", "callback_id", "context"],
        required: &["profile_id", "callback_id"],
    },
    ToolDef {
        name: "get_runtime_status",
        description: "获取应用/MCP/事件队列/服务运行状态",
        allowed: &[],
        required: &[],
    },
    ToolDef {
        name: "explain_match",
        description: "解释某个请求将命中哪条规则（P1）",
        allowed: &["service_id", "method", "url", "headers", "query"],
        required: &["service_id", "method", "url"],
    },
    ToolDef {
        name: "get_settings",
        description: "获取设置视图（P1）",
        allowed: &[],
        required: &[],
    },
    ToolDef {
        name: "update_settings",
        description: "更新设置（P1；不允许通过 MCP 修改 MCP 端口/自动启动）",
        allowed: &["limits", "redaction", "scenario_override"],
        required: &[],
    },
];

#[derive(Debug, Clone)]
pub struct ToolResult {
    pub is_error: bool,
    pub value: Value,
}

impl ToolResult {
    pub fn ok(value: Value) -> Self {
        Self {
            is_error: false,
            value,
        }
    }
    pub fn error(err: &ControlError) -> Self {
        Self {
            is_error: true,
            value: json!({
                "code": err.code,
                "message": err.message,
                "details": err.details,
            }),
        }
    }
    pub fn into_result(self) -> Value {
        let text = serde_json::to_string(&self.value).unwrap_or_else(|_| "{}".into());
        let mut result = json!({
            "content": [{ "type": "text", "text": text }],
            "isError": self.is_error,
        });
        if !self.is_error {
            result["structuredContent"] = self.value;
        }
        result
    }
}

#[derive(Clone)]
pub struct McpTools {
    control: Weak<ControlService>,
}

impl McpTools {
    pub fn new(control: Weak<ControlService>) -> Self {
        Self { control }
    }

    pub fn definitions() -> Vec<Value> {
        TOOL_DEFS
            .iter()
            .map(|def| {
                let mut properties = Map::new();
                for name in def.allowed {
                    properties.insert(
                        (*name).to_string(),
                        json!({
                            "type": prop_type(name),
                            "description": format!("参数 {}", name),
                        }),
                    );
                }
                let required: Vec<&str> = def.required.to_vec();
                json!({
                    "name": def.name,
                    "description": def.description,
                    "inputSchema": {
                        "type": "object",
                        "properties": properties,
                        "required": required,
                        "additionalProperties": false,
                    }
                })
            })
            .collect()
    }

    pub async fn call_from_params(&self, params: &Value) -> Result<ToolResult, (i64, String)> {
        let obj = params
            .as_object()
            .ok_or_else(|| (INVALID_PARAMS, "params must be an object".to_string()))?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| (INVALID_PARAMS, "params.name is required".to_string()))?;
        let def = TOOL_DEFS
            .iter()
            .find(|d| d.name == name)
            .ok_or_else(|| (INVALID_PARAMS, format!("Unknown tool: {}", name)))?;
        let empty = Map::new();
        let args = match obj.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(map)) => map,
            _ => return Err((INVALID_PARAMS, "arguments must be an object".to_string())),
        };
        if args.contains_key("forward_and_record") {
            let err = ControlError::new(
                "LEGACY_FIELD_REMOVED",
                "forward_and_record has been removed; use mode (mock|forward|record|mock_and_record) instead",
            );
            return Ok(ToolResult::error(&err));
        }
        for key in args.keys() {
            if !def.allowed.contains(&key.as_str()) {
                return Err((
                    INVALID_PARAMS,
                    format!("Unknown argument '{}' for tool {}", key, name),
                ));
            }
        }
        let Some(control) = self.control.upgrade() else {
            let err = ControlError::new("STARTUP_FAILED", "ControlService is not available");
            return Ok(ToolResult::error(&err));
        };
        match call_tool(&control, name, args).await {
            Ok(value) => Ok(ToolResult::ok(value)),
            Err(CallError::Business(e)) => Ok(ToolResult::error(&e)),
            Err(CallError::Protocol(code, msg)) => Err((code, msg)),
        }
    }
}

fn prop_type(name: &str) -> Value {
    match name {
        "enabled"
        | "is_regex"
        | "activate"
        | "dry_run"
        | "prune"
        | "apply"
        | "confirm_truncated"
        | "is_recording"
        | "all"
        | "activate_default"
        | "include_rules"
        | "replace"
        | "force"
        | "tls_verify"
        | "clear_profile"
        | "clear_nacos_register"
        | "clear_redaction"
        | "delete_rules"
        | "healthy_only" => json!("boolean"),
        "priority" | "status" | "from_ms" | "to_ms" | "limit" | "expected_revision"
        | "connect_timeout_ms" | "read_timeout_ms" | "timeout_ms" | "delay_ms" | "port" => {
            json!("integer")
        }
        "response" | "conditions" | "fault" | "upstream" | "redaction" | "nacos_register"
        | "scope" | "target" | "context" | "limits" | "scenario_override" | "headers" | "query"
        | "material" | "callbacks" => json!("object"),
        _ => json!("string"),
    }
}

async fn call_tool(
    control: &ControlService,
    name: &str,
    args: &Map<String, Value>,
) -> CallResult<Value> {
    if let Some(v) = dispatch_core(control, name, args).await? {
        return Ok(v);
    }
    if let Some(v) = dispatch_ext(control, name, args).await? {
        return Ok(v);
    }
    Err(CallError::protocol(format!("Unknown tool: {}", name)))
}

// ==================== argument helpers ====================

fn opt_str(args: &Map<String, Value>, key: &str) -> CallResult<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(CallError::protocol(format!(
            "argument {} must be a string",
            key
        ))),
    }
}

fn req_str(args: &Map<String, Value>, key: &str) -> CallResult<String> {
    opt_str(args, key)?
        .ok_or_else(|| CallError::protocol(format!("missing required argument: {}", key)))
}

fn opt_bool(args: &Map<String, Value>, key: &str) -> CallResult<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(CallError::protocol(format!(
            "argument {} must be a boolean",
            key
        ))),
    }
}

fn opt_i64(args: &Map<String, Value>, key: &str) -> CallResult<Option<i64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| CallError::protocol(format!("argument {} must be an integer", key))),
        Some(_) => Err(CallError::protocol(format!(
            "argument {} must be an integer",
            key
        ))),
    }
}

fn opt_u64(args: &Map<String, Value>, key: &str) -> CallResult<Option<u64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_u64().map(Some).ok_or_else(|| {
            CallError::protocol(format!("argument {} must be a non-negative integer", key))
        }),
        Some(_) => Err(CallError::protocol(format!(
            "argument {} must be a non-negative integer",
            key
        ))),
    }
}

fn camelize_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                let camel = snake_to_camel(&k);
                out.insert(camel, camelize_keys(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(camelize_keys).collect()),
        other => other,
    }
}

fn snake_to_camel(s: &str) -> String {
    if !s.contains('_') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut upper = false;
    for c in s.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_typed<T: DeserializeOwned>(args: &Map<String, Value>, key: &str) -> CallResult<Option<T>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(camelize_keys(v.clone()))
            .map(Some)
            .map_err(|e| CallError::protocol(format!("invalid {}: {}", key, e))),
    }
}

fn parse_mode(value: Option<&str>) -> CallResult<Option<RuleMode>> {
    match value {
        None => Ok(None),
        Some("mock") => Ok(Some(RuleMode::Mock)),
        Some("forward") => Ok(Some(RuleMode::Forward)),
        Some("record") => Ok(Some(RuleMode::Record)),
        Some("mock_and_record") => Ok(Some(RuleMode::MockAndRecord)),
        Some(other) => Err(CallError::protocol(format!("invalid mode: {}", other))),
    }
}

fn parse_rule_fields(args: &Map<String, Value>, create: bool) -> CallResult<RuleFields> {
    let mut fields = RuleFields {
        scenario_id: opt_str(args, "scenario_id")?,
        scenario_name: opt_str(args, "scenario_name")?,
        group_id: opt_str(args, "group_id")?,
        expected_revision: opt_u64(args, "expected_revision")?,
        ..Default::default()
    };
    if args.contains_key("name") {
        fields.name = Some(
            opt_str(args, "name")?
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        );
    }
    fields.url_pattern = opt_str(args, "url_pattern")?;
    fields.is_regex = opt_bool(args, "is_regex")?;
    fields.method = opt_str(args, "method")?;
    fields.enabled = opt_bool(args, "enabled")?;
    fields.priority = opt_i64(args, "priority")?.map(|v| v as i32);
    if args.contains_key("delay_ms") {
        fields.delay_ms = Some(opt_u64(args, "delay_ms")?);
    }
    if args.contains_key("conditions") {
        if args.get("conditions").is_some_and(Value::is_null) {
            fields.conditions = Some(RuleConditions::default());
        } else {
            fields.conditions = parse_typed::<RuleConditions>(args, "conditions")?;
        }
    }
    if args.contains_key("fault") {
        if args.get("fault").is_some_and(Value::is_null) {
            fields.fault = Some(None);
        } else {
            fields.fault = Some(parse_typed::<FaultConfig>(args, "fault")?);
        }
    }
    fields.response = parse_typed::<MockResponseSpec>(args, "response")?;
    fields.mock_response = opt_str(args, "mock_response")?;
    fields.use_script = opt_bool(args, "use_script")?;
    fields.source = opt_str(args, "source")?;
    if let Some(mode) = opt_str(args, "mode")? {
        let _ = parse_mode(Some(&mode))?;
        fields.mode = Some(mode);
    } else if create && args.contains_key("mode") && args.get("mode").is_some_and(Value::is_null) {
        fields.mode = None;
    }
    Ok(fields)
}

// ==================== core dispatch: services / rules / variants / scenarios ====================

async fn dispatch_core(
    control: &ControlService,
    name: &str,
    args: &Map<String, Value>,
) -> CallResult<Option<Value>> {
    match name {
        "list_services" => {
            let views = control.list_services().await?;
            Ok(Some(json!(views)))
        }
        "get_service" => {
            let id = req_str(args, "service_id")?;
            Ok(Some(json!(control.get_service(&id).await?)))
        }
        "create_service" => {
            let listen_addr = req_str(args, "listen_addr")?;
            let key = opt_str(args, "key")?;
            let name = opt_str(args, "name")?
                .or_else(|| key.clone())
                .ok_or_else(|| CallError::protocol("missing required argument: name or key"))?;
            let upstream = parse_typed::<UpstreamConfig>(args, "upstream")?;
            let redaction = parse_typed::<RedactionConfig>(args, "redaction")?;
            let nacos_register = parse_typed::<NacosRegisterConfig>(args, "nacos_register")?;
            let input = CreateServiceInput {
                id: opt_str(args, "id")?,
                key,
                name,
                listen_addr,
                target_url: opt_str(args, "target_url")?,
                upstream,
                profile_id: opt_str(args, "profile_id")?,
                tls_verify: opt_bool(args, "tls_verify")?,
                connect_timeout_ms: opt_u64(args, "connect_timeout_ms")?,
                read_timeout_ms: opt_u64(args, "read_timeout_ms")?,
                nacos_register,
                redaction,
            };
            Ok(Some(json!(control.create_service(input).await?)))
        }
        "update_service" => {
            let service_id = req_str(args, "service_id")?;
            let input = UpdateServiceInput {
                key: opt_str(args, "key")?,
                name: opt_str(args, "name")?,
                listen_addr: opt_str(args, "listen_addr")?,
                upstream: parse_typed::<UpstreamConfig>(args, "upstream")?,
                profile_id: opt_str(args, "profile_id")?,
                clear_profile: opt_bool(args, "clear_profile")?.unwrap_or(false),
                tls_verify: opt_bool(args, "tls_verify")?,
                connect_timeout_ms: opt_u64(args, "connect_timeout_ms")?,
                read_timeout_ms: opt_u64(args, "read_timeout_ms")?,
                nacos_register: parse_typed::<NacosRegisterConfig>(args, "nacos_register")?,
                clear_nacos_register: opt_bool(args, "clear_nacos_register")?.unwrap_or(false),
                redaction: parse_typed::<RedactionConfig>(args, "redaction")?,
                clear_redaction: opt_bool(args, "clear_redaction")?.unwrap_or(false),
                expected_revision: opt_u64(args, "expected_revision")?,
            };
            Ok(Some(json!(
                control.update_service(&service_id, input).await?
            )))
        }
        "delete_service" => {
            let id = req_str(args, "service_id")?;
            control
                .delete_service(&id, opt_u64(args, "expected_revision")?)
                .await?;
            Ok(Some(json!({"ok": true, "id": id})))
        }
        "start_service" => {
            let id = req_str(args, "service_id")?;
            Ok(Some(json!(control.start_service(&id).await?)))
        }
        "stop_service" => {
            let id = req_str(args, "service_id")?;
            Ok(Some(json!(control.stop_service(&id).await?)))
        }
        "restart_service" => {
            let id = req_str(args, "service_id")?;
            if let Some(expected) = opt_u64(args, "expected_revision")? {
                let view = control.get_service(&id).await?;
                if view.revision != expected {
                    return Err(
                        ControlError::revision_conflict(&id, expected, view.revision).into(),
                    );
                }
            }
            Ok(Some(json!(control.restart_service(&id).await?)))
        }
        "list_rules" => {
            let sid = req_str(args, "service_id")?;
            let rules = control.list_rules(&sid).await?;
            Ok(Some(Value::Array(
                rules.iter().map(|r| r.to_dto_json()).collect(),
            )))
        }
        "get_rule" => {
            let id = req_str(args, "rule_id")?;
            let rule = control.get_rule(&id).await?;
            Ok(Some(rule.to_dto_json()))
        }
        "create_rule" => {
            let service_id = req_str(args, "service_id")?;
            let fields = parse_rule_fields(args, true)?;
            let rule = control.create_rule(&service_id, fields).await?;
            Ok(Some(rule.to_dto_json()))
        }
        "update_rule" => {
            let id = req_str(args, "rule_id")?;
            let fields = parse_rule_fields(args, false)?;
            let rule = control.update_rule(&id, fields).await?;
            Ok(Some(rule.to_dto_json()))
        }
        "set_rule_enabled" => {
            let id = req_str(args, "rule_id")?;
            let enabled = opt_bool(args, "enabled")?
                .ok_or_else(|| CallError::protocol("missing required argument: enabled"))?;
            let rule = control
                .set_rule_enabled(&id, enabled, opt_u64(args, "expected_revision")?)
                .await?;
            Ok(Some(rule.to_dto_json()))
        }
        "set_rule_mode" => {
            let id = req_str(args, "rule_id")?;
            let mode = req_str(args, "mode")?;
            let rule = control
                .set_rule_mode(&id, &mode, opt_u64(args, "expected_revision")?)
                .await?;
            Ok(Some(rule.to_dto_json()))
        }
        "set_rule_fault" => {
            let id = req_str(args, "rule_id")?;
            let fault = if args.get("fault").is_some_and(Value::is_null) {
                None
            } else {
                parse_typed::<FaultConfig>(args, "fault")?
            };
            let rule = control
                .set_rule_fault(&id, fault, opt_u64(args, "expected_revision")?)
                .await?;
            Ok(Some(rule.to_dto_json()))
        }
        "delete_rule" => {
            let id = req_str(args, "rule_id")?;
            control
                .delete_rule(&id, opt_u64(args, "expected_revision")?)
                .await?;
            Ok(Some(json!({"ok": true, "id": id})))
        }
        "list_rule_groups" => {
            let service_id = req_str(args, "service_id")?;
            Ok(Some(json!(control.list_rule_groups(&service_id).await?)))
        }
        "create_rule_group" => {
            let service_id = req_str(args, "service_id")?;
            let name = opt_str(args, "name")?;
            Ok(Some(json!(
                control.create_rule_group(&service_id, name).await?
            )))
        }
        "rename_rule_group" => {
            let group_id = req_str(args, "group_id")?;
            if !args.contains_key("name") {
                return Err(CallError::protocol("missing required argument: name"));
            }
            let name = opt_str(args, "name")?;
            Ok(Some(json!(
                control.rename_rule_group(&group_id, name).await?
            )))
        }
        "delete_rule_group" => {
            let group_id = req_str(args, "group_id")?;
            let delete_rules = opt_bool(args, "delete_rules")?.unwrap_or(false);
            Ok(Some(json!(
                control.delete_rule_group(&group_id, delete_rules).await?
            )))
        }
        "set_rule_group" => {
            let rule_id = req_str(args, "rule_id")?;
            if !args.contains_key("group_id") {
                return Err(CallError::protocol("missing required argument: group_id"));
            }
            let group_id = opt_str(args, "group_id")?;
            let rule = control.set_rule_group(&rule_id, group_id).await?;
            Ok(Some(rule.to_dto_json()))
        }
        "set_rule_group_enabled" => {
            let group_id = req_str(args, "group_id")?;
            let enabled = opt_bool(args, "enabled")?
                .ok_or_else(|| CallError::protocol("missing required argument: enabled"))?;
            let group = control.get_rule_group_summary(&group_id).await?;
            let rule_ids = control.set_group_rules_enabled(&group_id, enabled).await?;
            Ok(Some(json!({
                "ok": true,
                "groupId": group.id,
                "serviceId": group.service_id,
                "enabled": enabled,
                "ruleIds": rule_ids,
            })))
        }
        "set_service_rules_enabled" => {
            let service_id = req_str(args, "service_id")?;
            let enabled = opt_bool(args, "enabled")?
                .ok_or_else(|| CallError::protocol("missing required argument: enabled"))?;
            let rule_ids = control
                .set_service_rules_enabled(&service_id, enabled)
                .await?;
            Ok(Some(json!({
                "ok": true,
                "serviceId": service_id,
                "enabled": enabled,
                "ruleIds": rule_ids,
            })))
        }
        "list_rule_conflicts" => {
            let service_id = req_str(args, "service_id")?;
            Ok(Some(json!(
                control.analyze_rule_conflicts(&service_id).await?
            )))
        }
        "list_response_variants" => {
            let rule_id = req_str(args, "rule_id")?;
            let rule = control.list_response_variants(&rule_id).await?;
            let items: Vec<Value> = rule
                .response_variants
                .iter()
                .enumerate()
                .map(|(pos, v)| {
                    json!({
                        "id": v.id,
                        "ruleId": v.rule_id,
                        "name": v.name,
                        "position": pos,
                        "response": v.response,
                        "kind": v.response.kind.to_string(),
                        "content": v.response.body,
                        "revision": rule.revision,
                    })
                })
                .collect();
            Ok(Some(Value::Array(items)))
        }
        "add_response_variant" => {
            let rule_id = req_str(args, "rule_id")?;
            let name = req_str(args, "name")?;
            let response = parse_typed::<MockResponseSpec>(args, "response")?;
            let kind = opt_str(args, "kind")?;
            let content = opt_str(args, "content")?;
            let input = AddVariantInput {
                rule_id,
                name,
                response,
                kind,
                content,
                activate: opt_bool(args, "activate")?.unwrap_or(false),
                expected_revision: opt_u64(args, "expected_revision")?,
            };
            let rule = control.add_response_variant(input).await?;
            Ok(Some(rule.to_dto_json()))
        }
        "rename_response_variant" => {
            let vid = req_str(args, "response_variant_id")?;
            let name = req_str(args, "name")?;
            let input = UpdateVariantInput {
                rule_id: opt_str(args, "rule_id")?,
                response_variant_id: vid,
                name: Some(name),
                response: None,
                kind: None,
                content: None,
                expected_revision: opt_u64(args, "expected_revision")?,
            };
            let rule = control.update_response_variant(input).await?;
            Ok(Some(rule.to_dto_json()))
        }
        "update_response_variant" => {
            let vid = req_str(args, "response_variant_id")?;
            let input = UpdateVariantInput {
                rule_id: opt_str(args, "rule_id")?,
                response_variant_id: vid,
                name: opt_str(args, "name")?,
                response: parse_typed::<MockResponseSpec>(args, "response")?,
                kind: opt_str(args, "kind")?,
                content: opt_str(args, "content")?,
                expected_revision: opt_u64(args, "expected_revision")?,
            };
            let rule = control.update_response_variant(input).await?;
            Ok(Some(rule.to_dto_json()))
        }
        "select_response_variant" => {
            let rule_id = req_str(args, "rule_id")?;
            let variant_id = match opt_str(args, "response_variant_id")? {
                Some(v) => Some(v),
                None => opt_str(args, "variant_id")?,
            };
            let rule = control
                .select_response_variant(
                    &rule_id,
                    variant_id.as_deref(),
                    opt_u64(args, "expected_revision")?,
                )
                .await?;
            Ok(Some(rule.to_dto_json()))
        }
        "delete_response_variant" => {
            let vid = req_str(args, "response_variant_id")?;
            let rule = control
                .delete_response_variant(&vid, opt_u64(args, "expected_revision")?)
                .await?;
            Ok(Some(rule.to_dto_json()))
        }
        "list_scenarios" => {
            let sid = req_str(args, "service_id")?;
            Ok(Some(json!(control.list_scenarios(&sid).await?)))
        }
        "create_scenario" => {
            let input = CreateScenarioInput {
                service_id: req_str(args, "service_id")?,
                name: req_str(args, "name")?,
                expected_revision: opt_u64(args, "expected_revision")?,
            };
            Ok(Some(json!(control.create_scenario(input).await?)))
        }
        "rename_scenario" => {
            let id = req_str(args, "scenario_id")?;
            let name = req_str(args, "name")?;
            Ok(Some(json!(
                control
                    .rename_scenario(&id, &name, opt_u64(args, "expected_revision")?)
                    .await?
            )))
        }
        "delete_scenario" => {
            let scenario_id = req_str(args, "scenario_id")?;
            let policy = match opt_str(args, "rule_policy")?.as_deref() {
                None | Some("reject") => ScenarioDeletePolicy::RejectIfNotEmpty,
                Some("delete") => ScenarioDeletePolicy::DeleteRules,
                Some("move") => {
                    let target = req_str(args, "target_scenario_id")?;
                    ScenarioDeletePolicy::MoveRulesTo {
                        target_scenario_id: target,
                    }
                }
                Some(other) => {
                    return Err(CallError::protocol(format!(
                        "invalid rule_policy: {}",
                        other
                    )));
                }
            };
            let input = DeleteScenarioInput {
                scenario_id,
                policy,
                activate_default: opt_bool(args, "activate_default")?.unwrap_or(false),
                dry_run: opt_bool(args, "dry_run")?.unwrap_or(false),
                expected_revision: opt_u64(args, "expected_revision")?,
            };
            Ok(Some(json!(control.delete_scenario(input).await?)))
        }
        "activate_scenario" => {
            let service_id = req_str(args, "service_id")?;
            let scenario_id = req_str(args, "scenario_id")?;
            let scenario = control
                .activate_scenario(
                    &service_id,
                    &scenario_id,
                    opt_u64(args, "expected_revision")?,
                )
                .await?;
            Ok(Some(json!({
                "serviceId": service_id,
                "activeScenarioId": scenario.id,
                "revision": scenario.revision,
            })))
        }
        "clone_scenario" => {
            let input = CloneScenarioInput {
                source_scenario_id: req_str(args, "source_scenario_id")?,
                name: req_str(args, "name")?,
                include_rules: opt_bool(args, "include_rules")?.unwrap_or(true),
                expected_revision: opt_u64(args, "expected_revision")?,
            };
            Ok(Some(json!(control.clone_scenario(input).await?)))
        }
        "get_runtime_status" => Ok(Some(json!(control.get_runtime_status().await?))),
        _ => Ok(None),
    }
}

// ==================== ext dispatch: events / import-export / nacos / profiles / settings ====================

fn parse_event_filter(args: &Map<String, Value>) -> CallResult<EventFilter> {
    let direction = match opt_str(args, "direction")?.as_deref() {
        None => None,
        Some("inbound") => Some(EventDirection::Inbound),
        Some("callback") => Some(EventDirection::Callback),
        Some(other) => return Err(CallError::protocol(format!("invalid direction: {}", other))),
    };
    let status = match opt_i64(args, "status")? {
        None => None,
        Some(v) if (100..=599).contains(&v) => Some(v as u16),
        Some(_) => return Err(CallError::protocol("status must be 100..=599")),
    };
    Ok(EventFilter {
        service_id: opt_str(args, "service_id")?,
        rule_id: opt_str(args, "rule_id")?,
        mode: opt_str(args, "mode")?,
        status,
        is_recording: opt_bool(args, "is_recording")?,
        direction,
        unmatched_reason: opt_str(args, "unmatched_reason")?,
        from_ms: opt_i64(args, "from_ms")?,
        to_ms: opt_i64(args, "to_ms")?,
    })
}

fn filter_is_empty(filter: &EventFilter) -> bool {
    filter.service_id.is_none()
        && filter.rule_id.is_none()
        && filter.mode.is_none()
        && filter.status.is_none()
        && filter.is_recording.is_none()
        && filter.direction.is_none()
        && filter.unmatched_reason.is_none()
        && filter.from_ms.is_none()
        && filter.to_ms.is_none()
}

fn parse_env_value(s: &str) -> CallResult<NacosEnvironment> {
    match s {
        "dev" => Ok(NacosEnvironment::Dev),
        "test" => Ok(NacosEnvironment::Test),
        "prod" => Ok(NacosEnvironment::Prod),
        "unknown" => Ok(NacosEnvironment::Unknown),
        other => Err(CallError::protocol(format!(
            "invalid environment: {}",
            other
        ))),
    }
}

fn parse_auth_mode(s: &str) -> CallResult<NacosAuthMode> {
    match s {
        "none" => Ok(NacosAuthMode::None),
        "username_password" => Ok(NacosAuthMode::UsernamePassword),
        "access_token" => Ok(NacosAuthMode::AccessToken),
        other => Err(CallError::protocol(format!("invalid auth_mode: {}", other))),
    }
}

async fn dispatch_ext(
    control: &ControlService,
    name: &str,
    args: &Map<String, Value>,
) -> CallResult<Option<Value>> {
    match name {
        "query_events" => {
            let filter = parse_event_filter(args)?;
            let query = EventQuery {
                filter,
                cursor: opt_str(args, "cursor")?,
                limit: opt_u64(args, "limit")?.map(|v| v as u32),
            };
            let page = control.query_events(query).await?;
            let items: Vec<RequestEvent> = page
                .items
                .iter()
                .map(|e| control.mcp_safe_view(e))
                .collect();
            Ok(Some(json!({
                "items": items,
                "nextCursor": page.next_cursor,
                "hasMore": page.has_more,
                "total": page.total,
            })))
        }
        "count_events" => {
            let filter = parse_event_filter(args)?;
            let count = control.count_events(filter).await?;
            Ok(Some(json!({"count": count})))
        }
        "get_event" => {
            let id = req_str(args, "event_id")?;
            let event = control.get_event(&id).await?;
            Ok(Some(json!(control.mcp_safe_view(&event))))
        }
        "clear_events" => {
            let filter = parse_event_filter(args)?;
            let all = opt_bool(args, "all")?.unwrap_or(false);
            if !all && filter_is_empty(&filter) {
                return Err(ControlError::validation(
                    "clear_events requires all=true or at least one filter",
                    None,
                )
                .into());
            }
            let deleted = control.clear_events(filter).await?;
            Ok(Some(json!({"deleted": deleted})))
        }
        "export_events" => {
            let filter = parse_event_filter(args)?;
            let export = control
                .export_events(
                    filter,
                    opt_u64(args, "limit")?.map(|v| v as u32),
                    opt_str(args, "cursor")?,
                )
                .await?;
            Ok(Some(json!(export)))
        }
        "convert_event_to_rule" => {
            let event_id = req_str(args, "event_id")?;
            let target = parse_typed::<EventRuleTarget>(args, "target")?
                .ok_or_else(|| CallError::protocol("missing required argument: target"))?;
            let input = EventToRuleInput {
                event_id,
                service_id: opt_str(args, "service_id")?,
                scenario_id: opt_str(args, "scenario_id")?,
                target,
                confirm_truncated: opt_bool(args, "confirm_truncated")?.unwrap_or(false),
                apply: opt_bool(args, "apply")?.unwrap_or(false),
                expected_revision: opt_u64(args, "expected_revision")?,
            };
            let preview = control.event_to_rule(input).await?;
            Ok(Some(json!(preview)))
        }
        "export_config" => {
            let scope_kind = args
                .get("scope")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| "all".to_string());
            let scope = ExportScope {
                kind: scope_kind,
                id: opt_str(args, "id")?,
            };
            let format = match opt_str(args, "format")?.as_deref() {
                None | Some("yaml") => ImportFormat::Yaml,
                Some("json") => ImportFormat::Json,
                Some(other) => {
                    return Err(CallError::protocol(format!("invalid format: {}", other)));
                }
            };
            let result = control.export_config(scope, format).await?;
            Ok(Some(json!(result)))
        }
        "import_config" => {
            let format = match opt_str(args, "format")?.as_deref() {
                None | Some("yaml") => ImportFormat::Yaml,
                Some("json") => ImportFormat::Json,
                Some(other) => {
                    return Err(CallError::protocol(format!("invalid format: {}", other)));
                }
            };
            let input = ImportConfigInput {
                format,
                content: req_str(args, "content")?,
                dry_run: opt_bool(args, "dry_run")?.unwrap_or(true),
                prune: opt_bool(args, "prune")?.unwrap_or(false),
            };
            let report = control.import_config(input).await?;
            Ok(Some(json!(report)))
        }
        "import_har" => Err(ControlError::new(
            "NOT_IMPLEMENTED",
            "import_har is P1 in M1 and not enabled in this build",
        )
        .into()),
        "list_nacos_connections" => {
            let conns = control.list_nacos_connections().await?;
            Ok(Some(json!(conns)))
        }
        "upsert_nacos_connection" => {
            let input = UpsertNacosConnectionInput {
                id: opt_str(args, "id")?,
                key: req_str(args, "key")?,
                name: req_str(args, "name")?,
                server_addr: req_str(args, "server_addr")?,
                namespace: opt_str(args, "namespace")?,
                group_name: opt_str(args, "group_name")?,
                environment: match opt_str(args, "environment")? {
                    Some(s) => Some(parse_env_value(&s)?),
                    None => None,
                },
                auth_mode: match opt_str(args, "auth_mode")? {
                    Some(s) => Some(parse_auth_mode(&s)?),
                    None => None,
                },
                username: opt_str(args, "username")?,
                password: opt_str(args, "password")?,
                password_env: opt_str(args, "password_env")?,
                access_token: opt_str(args, "access_token")?,
                access_token_env: opt_str(args, "access_token_env")?,
                tls_verify: opt_bool(args, "tls_verify")?,
                timeout_ms: opt_u64(args, "timeout_ms")?,
            };
            let view = control.upsert_nacos_connection(input).await?;
            Ok(Some(json!(view)))
        }
        "delete_nacos_connection" => {
            let id = req_str(args, "connection_id")?;
            control.delete_nacos_connection(&id).await?;
            Ok(Some(json!({"ok": true})))
        }
        "test_nacos_connection" => {
            let id = req_str(args, "connection_id")?;
            let result = control.test_nacos_connection(&id).await?;
            Ok(Some(json!(result)))
        }
        "get_nacos_status" => {
            let status = control
                .get_nacos_status(opt_str(args, "service_id")?)
                .await?;
            Ok(Some(json!(status)))
        }
        "retry_nacos_registration" => {
            let id = req_str(args, "service_id")?;
            control.retry_nacos_registration(&id).await?;
            Ok(Some(json!({"ok": true})))
        }
        "list_profiles" => {
            let profiles = control.list_profiles().await?;
            Ok(Some(json!(profiles)))
        }
        "upsert_profile" => {
            let input = UpsertProfileInput {
                id: opt_str(args, "id")?,
                key: req_str(args, "key")?,
                name: req_str(args, "name")?,
                description: opt_str(args, "description")?,
                default_charset: match opt_str(args, "default_charset")? {
                    Some(s) => Some(Charset::parse(&s).ok_or_else(|| {
                        CallError::protocol(format!("invalid default_charset: {}", s))
                    })?),
                    None => None,
                },
                callbacks: parse_typed::<Vec<CallbackTemplate>>(args, "callbacks")?,
                expected_revision: None,
            };
            let view = control.upsert_profile(input).await?;
            Ok(Some(json!(view)))
        }
        "delete_profile" => {
            let id = req_str(args, "profile_id")?;
            control
                .delete_profile(&id, opt_bool(args, "force")?.unwrap_or(false))
                .await?;
            Ok(Some(json!({"ok": true})))
        }
        "list_key_refs" => {
            let id = req_str(args, "profile_id")?;
            let refs = control.list_key_refs(&id).await?;
            Ok(Some(json!(refs)))
        }
        "upsert_key_ref" => {
            let mut material: Option<KeyMaterialInput> = None;
            if let Some(m) = args.get("material")
                && !m.is_null()
            {
                let obj = m
                    .as_object()
                    .ok_or_else(|| CallError::protocol("material must be an object"))?;
                let format = obj
                    .get("format")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| CallError::protocol("material.format is required"))?
                    .to_string();
                let value = obj
                    .get("value")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| CallError::protocol("material.value is required"))?
                    .to_string();
                let password = obj
                    .get("password")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                material = Some(KeyMaterialInput {
                    format,
                    value,
                    password,
                });
            }
            let input = UpsertKeyRefInput {
                id: opt_str(args, "id")?,
                profile_id: req_str(args, "profile_id")?,
                name: req_str(args, "name")?,
                key_type: req_str(args, "key_type")?,
                algorithm_hint: opt_str(args, "algorithm_hint")?,
                material,
                replace: opt_bool(args, "replace")?.unwrap_or(false),
            };
            let view = control.upsert_key_ref(input).await?;
            Ok(Some(json!(view)))
        }
        "delete_key_ref" => {
            let id = req_str(args, "key_ref_id")?;
            control.delete_key_ref(&id).await?;
            Ok(Some(json!({"ok": true})))
        }
        "test_key_ref" => {
            let input = TestKeyRefInput {
                key_ref_id: req_str(args, "key_ref_id")?,
                algorithm: req_str(args, "algorithm")?,
                data: opt_str(args, "data")?.unwrap_or_default(),
                data_encoding: opt_str(args, "data_encoding")?,
                signature: opt_str(args, "signature")?,
                signature_encoding: opt_str(args, "signature_encoding")?,
                iv: opt_str(args, "iv")?,
                iv_encoding: opt_str(args, "iv_encoding")?,
                output_encoding: opt_str(args, "output_encoding")?,
            };
            let result = control.test_key_ref(input).await?;
            Ok(Some(json!(result)))
        }
        "trigger_callback" => {
            let input = TriggerCallbackInput {
                profile_id: req_str(args, "profile_id")?,
                callback_id: req_str(args, "callback_id")?,
                context: args.get("context").cloned().filter(|v| !v.is_null()),
            };
            let result = control.trigger_callback(input).await?;
            Ok(Some(json!(result)))
        }
        "get_settings" => Ok(Some(json!(control.get_settings()))),
        "update_settings" => {
            let mut patch = SettingsPatch::default();
            if let Some(v) = args.get("limits")
                && !v.is_null()
            {
                patch.limits = Some(
                    serde_json::from_value(camelize_keys(v.clone()))
                        .map_err(|e| CallError::protocol(format!("invalid limits: {}", e)))?,
                );
            }
            if let Some(v) = args.get("redaction")
                && !v.is_null()
            {
                patch.redaction = Some(
                    serde_json::from_value(camelize_keys(v.clone()))
                        .map_err(|e| CallError::protocol(format!("invalid redaction: {}", e)))?,
                );
            }
            if let Some(v) = args.get("scenario_override")
                && !v.is_null()
            {
                patch.scenario_override = Some(
                    serde_json::from_value(camelize_keys(v.clone())).map_err(|e| {
                        CallError::protocol(format!("invalid scenario_override: {}", e))
                    })?,
                );
            }
            if patch.limits.is_none()
                && patch.redaction.is_none()
                && patch.scenario_override.is_none()
            {
                return Err(ControlError::validation("no settings fields provided", None).into());
            }
            let view = control.update_settings(patch).await?;
            Ok(Some(json!(view)))
        }
        "explain_match" => {
            let service_id = req_str(args, "service_id")?;
            let method = req_str(args, "method")?;
            let url = req_str(args, "url")?;
            let mut headers: BTreeMap<String, Vec<String>> = BTreeMap::new();
            if let Some(h) = args.get("headers").and_then(|v| v.as_object()) {
                for (k, v) in h {
                    let values = match v {
                        Value::String(s) => vec![s.clone()],
                        Value::Array(arr) => arr
                            .iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect(),
                        other => vec![other.to_string()],
                    };
                    headers.insert(k.to_ascii_lowercase(), values);
                }
            }
            let mut query: BTreeMap<String, Vec<String>> = BTreeMap::new();
            if let Some(q) = args.get("query").and_then(|v| v.as_object()) {
                for (k, v) in q {
                    let values = match v {
                        Value::String(s) => vec![s.clone()],
                        Value::Array(arr) => arr
                            .iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect(),
                        other => vec![other.to_string()],
                    };
                    query.insert(k.clone(), values);
                }
            }
            let scenarios = control.list_scenarios(&service_id).await?;
            let rules = control.list_rules(&service_id).await?;
            let snapshot = crate::proxy::RuleSnapshot::build(&service_id, 0, scenarios, rules);
            let result = snapshot.match_request(&method, &url, &headers, &query, None);
            let value = match result {
                crate::proxy::MatchResult::Matched {
                    rule,
                    tier,
                    match_reason,
                    ..
                } => json!({
                    "matchedRuleId": rule.id,
                    "matchedRuleName": rule.name,
                    "tier": format!("{:?}", tier),
                    "reason": match_reason,
                    "matchReason": match_reason,
                    "unmatchedReason": Value::Null,
                }),
                crate::proxy::MatchResult::Unmatched { reason, .. } => json!({
                    "matchedRuleId": Value::Null,
                    "reason": reason.as_str(),
                    "matchReason": Value::Null,
                    "unmatchedReason": reason.as_str(),
                }),
                crate::proxy::MatchResult::ScenarioNotFound { name } => json!({
                    "reason": "SCENARIO_NOT_FOUND",
                    "scenarioName": name,
                }),
            };
            Ok(Some(value))
        }
        _ => Ok(None),
    }
}
