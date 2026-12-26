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

//! MCP 协议层：JSON-RPC 2.0 消息分发

use serde_json::{Value, json};

use super::tools::{McpTools, ToolResult};

pub const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
const SERVER_NAME: &str = "mockproxyrs";

const INSTRUCTIONS: &str = r#"Mockproxyrs 桌面应用 M1 控制面。本说明覆盖工具流程、数据模型、响应/脚本 API、场景、事件、Nacos、导入导出与错误约定。

## 调用流程
1. list_services 获取 serviceId（含 running/state/boundAddr/nacosRegistration/revision）。
2. list_rules / create_rule / update_rule 管理规则；变更实时同步到运行中代理，无需重启。
3. 场景用 list_scenarios / create_scenario / activate_scenario / clone_scenario；事件用 query_events / count_events / get_event。
4. 服务生命周期：start_service / stop_service / restart_service（restart 会先注销 Nacos 实例并释放端口再重新 bind 与注册）。

## 数据模型
MockRule 字段：id、serviceId、scenarioId、groupId（所属规则分组，null 表示未分组；只影响组织展示不影响匹配）、name（仅展示，可为 null）、urlPattern、isRegex、method（ALL/GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS）、priority（降序）、enabled（禁用规则不参与匹配）、mode（mock|forward|record|mock_and_record）、delayMs、conditions、fault、response、responseVariants、selectedVariantId、source。
- response 是统一的结构化响应 MockResponseSpec：{ kind: static|script, status, headers:[{name,value}], contentType, charset: utf-8|gbk|gb18030|null, bodyEncoding: text|base64, body }；省略字段按默认补齐（kind=static、status=200、headers=[]、contentType=null、charset=null、bodyEncoding=text、body=""）。
- 旧字段 mockResponse / useScript 仅作只读兼容输出与局部兼容输入；response 与 mock_response/use_script 同传返回 RESPONSE_CONFLICT；forward_and_record 已 REMOVED，使用 mode 替代，显式传入返回 LEGACY_FIELD_REMOVED。
- 带迁移标记的规则 requiresModeChoice=true，必须显式 set_rule_mode 或 update_rule 传 mode 后才能启用（RULE_REQUIRES_MODE_CHOICE），没有绕过参数。
- mock_and_record：转发并记录真实上游响应，但返回给客户端的仍是规则 Mock 响应（静态/脚本）；无上游或上游失败时客户端仍收到 Mock，事件记录 NO_ROUTE/上游错误，事件 response_* 为采集到的真实上游响应（is_mock=true、forwarded=true、is_recording=true）。

## 匹配与场景
优先级 priority 降序，同优先级按 6 档顺序：EXACT_PATH_METHOD → EXACT_PATH_ALL → EXACT_FULL_URL_METHOD → EXACT_FULL_URL_ALL → REGEX_METHOD → REGEX_ALL，同档再按 created_at 降序（较新者优先）/id 降序确定性决胜；禁用规则不参与；重复匹配条件不再拒绝保存，改由 list_rule_conflicts 提示（非阻断）。
场景 Scenario 由 service 拥有，每个服务有 default 场景；同一时刻只有一个 active 场景；clone_scenario 可深复制规则与变体。

## 规则分组与冲突校验
- 分组工具：list_rule_groups / create_rule_group / rename_rule_group / delete_rule_group / set_rule_group / set_rule_group_enabled / set_service_rules_enabled；分组只属于服务、不支持嵌套，删除分组默认把组内规则移至未分组（delete_rules=true 才连带删除）。
- create_rule 可传 group_id；update_rule 不触碰分组归属（移动分组用 set_rule_group，传 null 移出）；分组批量启停写的是每条规则的 enabled（单事务 + 单次快照刷新 + 一条轻量 batchEnabled 事件）。
- list_rule_conflicts 只读分析已启用规则，且只在同一场景、条件指纹相同的规则内判定（跨场景/条件不同不竞争）：C1 精确重复、C2 正则同模式重复为 error（必报），C4 精确规则按全序确实先于正则命中时为 info；C3 不同正则语义重叠留待运行时检测；C5（同 pattern 具体方法 vs ALL）不报。胜负与运行时共用全序（priority → 6 档 → created_at 降序 → id 降序）；报告含参与规则明细、scenarioId、conditional 与 winRuleId；冲突不阻止保存/启用。

## 脚本 API（kind=script）
request.method/url/path/query/headers/body/bodyBase64/charset，defaultResponse（规则的 status/headers/contentType/charset），console.log。
返回形态：
1. 非 undefined 值：对象/数组 JSON.stringify，字符串原样；status/headers/contentType/charset 默认取规则 response。
2. { status, headers?, contentType?, charset?, body?, bodyBase64? }：status 必须为 200~599 整数；headers 可为对象或 [{name,value}]；body 为字符串，bodyBase64 为原始字节；contentType 与 headers 中 Content-Type 不允许冲突。
crypto host API（密钥通过 KeyRef 名称引用，永不可读回）：digest、hmac({algorithm:"HMAC-SHA256",keyRef,data})、sign({algorithm:"RSA_PKCS1_SHA256"|"RSA_PKCS1_SHA1",keyRef,data})、verify、encrypt/decrypt（RSA_PKCS1_ENCRYPT、AES-128-CBC、AES-256-CBC；AES-CBC 必填 16 字节 iv，PKCS#7 padding）、base64Encode/base64Decode、hexEncode/hexDecode、encodeCharset({text,charset})、decodeCharset({data,charset})。
响应 charset：contentType 中的 charset 与显式 charset 冲突返回 INVALID_RESPONSE；未指定时按 contentType > profile.defaultCharset > utf-8 推导；非 UTF-8 文本按 GBK/GB18030 严格编码。

## 事件与安全投影
query_events / count_events / get_event / export_events 始终返回安全投影：无论 raw 模式是否开启，raw 存储事件 body 为 null 且 omitted=true，敏感头始终掩码为 ***；headers 为有序 HeaderEntry[]，保留重复头。EventQuery.mode=none 映射 SQL mode IS NULL。convert_event_to_rule 保留事件 encoding/charset，body 被 omitted 时返回 EVENT_BODY_TRUNCATED。mock_and_record 事件的 response_* 为已记录的真实上游响应（供查看/转规则），客户端实际收到的是命中规则的 Mock 响应。

## Nacos 隔离护栏
注册仅允许 environment=dev|test（prod 硬拒绝 NACOS_PRODUCTION_BLOCKED，unknown 拒绝 NACOS_ENVIRONMENT_UNVERIFIED）；目标为共享默认 namespace/group 时必须 allowSharedTarget=true。mockproxy 实例携带 metadata mockproxy=true；上游发现排除 mockproxy 实例与自身地址。凭证只写不回显，环境变量名可见、值不出现在任何返回/事件/日志中。

## 导入导出与错误
import_config 支持 yaml/json（同一 schema），dry_run 默认 true；包含 password/accessToken/secretRef 字段直接 SECRET_FIELD_FORBIDDEN；export_config 扫描敏感头与硬编码密钥。
业务错误以 isError:true 返回 JSON：{"code":"...","message":"...","details":...}；协议参数错误返回 JSON-RPC -32602。所有 mutation 接受 expected_revision；冲突返回 REVISION_CONFLICT 且不静默覆盖。工具签名可能随版本变化，升级后请重新调用 tools/list。

## 接入文档
第三方接口通过配置覆盖 base URL：docs/guides/third-party-base-url.md；Nacos 2.3.0 本地接入与 NAS 隔离环境：docs/guides/nacos-local.md；银行 Profile 模板与测试向量：docs/design/templates/README.md。"#;

pub async fn handle_message(raw: &str, tools: &McpTools) -> Option<String> {
    let value: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Some(error_response(
                Value::Null,
                PARSE_ERROR,
                &format!("Parse error: {}", e),
            ));
        }
    };
    let Some(req) = value.as_object() else {
        return Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "Request must be a JSON-RPC object",
        ));
    };
    let id = req.get("id")?;
    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => initialize(&params),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": McpTools::definitions() })),
        "tools/call" => tools
            .call_from_params(&params)
            .await
            .map(ToolResult::into_result),
        _ => Err((METHOD_NOT_FOUND, format!("Method not found: {}", method))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string(),
        Err((code, message)) => error_response(id.clone(), code, &message),
    })
}

fn initialize(params: &Value) -> std::result::Result<Value, (i64, String)> {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(LATEST_PROTOCOL_VERSION);
    let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        LATEST_PROTOCOL_VERSION
    };
    Ok(json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
        "instructions": format!("服务端版本 {}。\n{}", env!("CARGO_PKG_VERSION"), INSTRUCTIONS),
    }))
}

fn error_response(id: Value, code: i64, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Weak;

    fn tools() -> McpTools {
        McpTools::new(Weak::new())
    }

    #[tokio::test]
    async fn test_parse_error_and_ping() {
        let tools = tools();
        let v: Value =
            serde_json::from_str(&handle_message("not json", &tools).await.unwrap()).unwrap();
        assert_eq!(v["error"]["code"], PARSE_ERROR);
        let v: Value = serde_json::from_str(
            &handle_message(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#, &tools)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(v["result"], json!({}));
    }

    #[tokio::test]
    async fn test_initialize_and_instructions_keywords() {
        let tools = tools();
        let resp = handle_message(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            &tools,
        )
        .await
        .unwrap();
        let v: Value = serde_json::from_str(&resp).unwrap();
        assert_eq!(v["result"]["protocolVersion"], "2025-03-26");
        let instr = v["result"]["instructions"].as_str().unwrap();
        for kw in [
            "mode",
            "response",
            "bodyBase64",
            "encodeCharset",
            "decodeCharset",
            "crypto",
            "Scenario",
            "scenario",
            "Nacos",
            "count_events",
            "restart_service",
            "REMOVED",
            "forward_and_record",
            "expected_revision",
            "raw",
            "mockproxy",
            "MockResponseSpec",
        ] {
            assert!(instr.contains(kw), "instructions missing keyword: {}", kw);
        }
        for old in [
            "未启用的规则仍参与匹配",
            "后保存的覆盖先保存的",
            "无优先级",
            "正则无优先级",
        ] {
            assert!(
                !instr.contains(old),
                "instructions contains stale semantics: {}",
                old
            );
        }
    }

    #[tokio::test]
    async fn test_tools_list_and_unknown_tool() {
        let tools = tools();
        let v: Value = serde_json::from_str(
            &handle_message(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#, &tools)
                .await
                .unwrap(),
        )
        .unwrap();
        let names: Vec<&str> = v["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for expected in [
            "list_services",
            "create_rule",
            "update_rule",
            "select_response_variant",
            "clone_scenario",
            "count_events",
            "restart_service",
            "create_service",
            "upsert_nacos_connection",
            "upsert_key_ref",
            "import_config",
            "export_config",
        ] {
            assert!(names.contains(&expected), "missing tool {}", expected);
        }
        assert!(
            names.len() >= 50,
            "expected full M1 tool surface, got {}",
            names.len()
        );
        let v: Value = serde_json::from_str(
            &handle_message(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#,
                &tools,
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(v["error"]["code"], INVALID_PARAMS);
    }

    #[tokio::test]
    async fn test_forward_and_record_is_legacy_error() {
        let tools = tools();
        let v: Value = serde_json::from_str(
            &handle_message(
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"create_rule","arguments":{"forward_and_record":true}}}"#,
                &tools,
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(v["result"]["isError"], true);
        assert!(
            v["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("LEGACY_FIELD_REMOVED")
        );
    }
}
