//! M1 MCP 工具端到端验收（通过 JSON-RPC handle_message 调用真实 ControlService）

mod common;

use std::sync::Arc;

use common::*;
use mockproxyrs_core::control::service::ControlService;
use mockproxyrs_core::mcp::{McpTools, handle_message};
use serde_json::{Value, json};

struct McpHarness {
    control: Arc<ControlService>,
    tools: McpTools,
}

impl McpHarness {
    async fn new() -> Self {
        let control = new_control().await;
        let tools = McpTools::new(Arc::downgrade(&control));
        Self { control, tools }
    }

    async fn rpc(&self, value: Value) -> Value {
        let text = value.to_string();
        let resp = handle_message(&text, &self.tools)
            .await
            .expect("response expected");
        serde_json::from_str(&resp).unwrap()
    }

    /// 调用工具，返回 (isError, 解析后的正文 JSON 或原始文本)
    async fn call(&self, name: &str, arguments: Value) -> (bool, Value) {
        let resp = self
            .rpc(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            }))
            .await;
        if !resp["error"].is_null() {
            return (true, resp["error"].clone());
        }
        let result = &resp["result"];
        let is_error = result["isError"].as_bool().unwrap_or(false);
        let text = result["content"][0]["text"].as_str().unwrap_or("null");
        let parsed = serde_json::from_str::<Value>(text).unwrap_or(Value::String(text.to_string()));
        (is_error, parsed)
    }
}

#[tokio::test]
async fn mcp_initialize_tools_list_and_instructions() {
    let h = McpHarness::new().await;
    let resp = h
        .rpc(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}))
        .await;
    assert_eq!(resp["result"]["serverInfo"]["name"], "mockproxyrs");
    let instructions = resp["result"]["instructions"].as_str().unwrap();
    for kw in [
        "mode",
        "mock_and_record",
        "response",
        "bodyBase64",
        "encodeCharset",
        "decodeCharset",
        "crypto",
        "Nacos",
        "count_events",
        "restart_service",
        "REMOVED",
        "expected_revision",
        "mockproxy",
    ] {
        assert!(instructions.contains(kw), "missing keyword: {}", kw);
    }
    let resp = h
        .rpc(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
        .await;
    let tools = resp["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= 50, "tool count {}", tools.len());
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for expected in [
        "list_services",
        "create_service",
        "restart_service",
        "create_rule",
        "set_rule_mode",
        "list_scenarios",
        "activate_scenario",
        "clone_scenario",
        "query_events",
        "count_events",
        "convert_event_to_rule",
        "export_config",
        "import_config",
        "upsert_nacos_connection",
        "upsert_key_ref",
        "get_runtime_status",
        "update_settings",
    ] {
        assert!(names.contains(&expected), "missing tool {}", expected);
    }
    // schema 中不得再出现 forward_and_record
    for tool in tools {
        let schema = &tool["inputSchema"];
        assert!(
            schema["properties"].get("forward_and_record").is_none(),
            "tool {} exposes forward_and_record",
            tool["name"]
        );
    }
}

#[tokio::test]
async fn mcp_rule_response_compat_and_conflicts() {
    let h = McpHarness::new().await;
    let (is_err, svc) = h
        .call(
            "create_service",
            json!({"key":"bank-a", "name":"Bank A", "listen_addr":"127.0.0.1:0"}),
        )
        .await;
    assert!(!is_err, "create_service: {:?}", svc);
    let service_id = svc["id"].as_str().unwrap().to_string();

    let (is_err, rule) = h
        .call(
            "create_rule",
            json!({
                "service_id": service_id,
                "url_pattern": "/api/a",
                "method": "POST",
                "response": {
                    "kind": "static",
                    "status": 201,
                    "headers": [{"name":"X-A","value":"1"}],
                    "contentType": "application/json",
                    "charset": "utf-8",
                    "body": "{\"ok\":true}"
                }
            }),
        )
        .await;
    assert!(!is_err, "create_rule: {:?}", rule);
    let rule_id = rule["id"].as_str().unwrap().to_string();
    assert_eq!(rule["response"]["status"], 201);
    assert_eq!(rule["mockResponse"], "{\"ok\":true}");
    assert_eq!(rule["useScript"], false);
    assert!(rule["revision"].as_u64().unwrap() >= 1);

    // response 全量替换 + 缺省补默认
    let (is_err, updated) = h
        .call(
            "update_rule",
            json!({
                "rule_id": rule_id,
                "response": {"body": "{\"v\":2}"}
            }),
        )
        .await;
    assert!(!is_err, "update_rule: {:?}", updated);
    assert_eq!(updated["response"]["status"], 200);
    assert_eq!(updated["response"]["headers"], json!([]));
    assert!(updated["response"]["contentType"].is_null());
    assert_eq!(updated["response"]["body"], "{\"v\":2}");

    // 仅 mock_response 只改 body，保留其他字段
    let (is_err, updated2) = h
        .call(
            "update_rule",
            json!({"rule_id": rule_id, "mock_response": "{\"v\":3}"}),
        )
        .await;
    assert!(!is_err);
    assert_eq!(updated2["response"]["body"], "{\"v\":3}");
    assert_eq!(updated2["response"]["status"], 200);

    // response 与旧字段同传 → RESPONSE_CONFLICT
    let (is_err, err) = h
        .call(
            "update_rule",
            json!({
                "rule_id": rule_id,
                "response": {"body": "x"},
                "mock_response": "y"
            }),
        )
        .await;
    assert!(is_err);
    assert_eq!(err["code"], "RESPONSE_CONFLICT");

    // forward_and_record 已移除
    let (is_err, err) = h
        .call(
            "update_rule",
            json!({"rule_id": rule_id, "forward_and_record": true}),
        )
        .await;
    assert!(is_err);
    assert_eq!(err["code"], "LEGACY_FIELD_REMOVED");

    // 未知参数 → JSON-RPC -32602
    let resp = h
        .rpc(json!({
            "jsonrpc":"2.0","id":9,"method":"tools/call",
            "params":{"name":"get_rule","arguments":{"rule_id": rule_id, "bogus": 1}}
        }))
        .await;
    assert_eq!(resp["error"]["code"], -32602);

    // 旧字段创建：mock_response + use_script=true
    let (is_err, script_rule) = h
        .call(
            "create_rule",
            json!({
                "service_id": service_id,
                "url_pattern": "/api/script",
                "mock_response": "return { status: 200, body: 'x' };",
                "use_script": true
            }),
        )
        .await;
    assert!(!is_err, "{:?}", script_rule);
    assert_eq!(script_rule["response"]["kind"], "script");
    assert_eq!(script_rule["response"]["charset"], "utf-8");
    assert_eq!(script_rule["useScript"], true);

    // 变体：content/kind + response 互斥；content 只改 body
    let (is_err, with_variant) = h
        .call(
            "add_response_variant",
            json!({"rule_id": rule_id, "name": "v1", "content": "{\"variant\":1}", "kind": "static"}),
        )
        .await;
    assert!(!is_err, "{:?}", with_variant);
    let variant_id = with_variant["responseVariants"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (is_err, list) = h
        .call("list_response_variants", json!({"rule_id": rule_id}))
        .await;
    assert!(!is_err);
    assert_eq!(list[0]["kind"], "static");
    assert_eq!(list[0]["content"], "{\"variant\":1}");
    assert!(list[0]["response"]["body"].is_string());
    assert!(list[0]["revision"].as_u64().is_some());

    let (is_err, conflict) = h
        .call(
            "update_response_variant",
            json!({
                "response_variant_id": variant_id,
                "response": {"body": "a"},
                "content": "b"
            }),
        )
        .await;
    assert!(is_err);
    assert_eq!(conflict["code"], "RESPONSE_CONFLICT");

    // 仅 content：保留原 kind 与其他字段
    let (is_err, updated) = h
        .call(
            "update_response_variant",
            json!({"response_variant_id": variant_id, "content": "{\"variant\":2}"}),
        )
        .await;
    assert!(!is_err, "{:?}", updated);
    assert_eq!(
        updated["responseVariants"][0]["response"]["body"],
        "{\"variant\":2}"
    );
    assert_eq!(updated["responseVariants"][0]["response"]["kind"], "static");
}

#[tokio::test]
async fn mcp_scenario_events_and_convert_flow() {
    let h = McpHarness::new().await;
    let (_, svc) = h
        .call(
            "create_service",
            json!({"name":"flow", "listen_addr":"127.0.0.1:0"}),
        )
        .await;
    let service_id = svc["id"].as_str().unwrap().to_string();
    let (_, _) = h
        .call(
            "create_rule",
            json!({
                "service_id": service_id,
                "url_pattern": "/hello",
                "method": "GET",
                "response": {"status": 200, "body": "{\"hello\":\"world\"}"}
            }),
        )
        .await;
    // 启动服务
    let (is_err, started) = h
        .call("start_service", json!({"service_id": service_id}))
        .await;
    assert!(!is_err, "{:?}", started);
    let bound = started["boundAddr"].as_str().unwrap().to_string();
    let port: u16 = bound.rsplit(':').next().unwrap().parse().unwrap();
    let r = send(
        port,
        "GET",
        "/hello",
        &[("Authorization", "Bearer t0ken")],
        None,
    )
    .await
    .unwrap();
    assert_eq!(r.status, 200);

    // 等事件可用
    let mut got = false;
    let mut items = Value::Null;
    for _ in 0..40 {
        let (is_err, page) = h
            .call("query_events", json!({"service_id": service_id}))
            .await;
        assert!(!is_err, "{:?}", page);
        if page["items"]
            .as_array()
            .map(|a| !a.is_empty())
            .unwrap_or(false)
        {
            got = true;
            items = page;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(got, "events not captured");
    assert_eq!(
        items["items"][0]["requestHeaders"][0]["name"]
            .as_str()
            .unwrap()
            .to_lowercase(),
        "authorization"
    );
    assert_eq!(items["items"][0]["requestHeaders"][0]["value"], "***");
    assert!(items["total"].as_u64().unwrap() >= 1);

    let (_, count) = h
        .call("count_events", json!({"service_id": service_id}))
        .await;
    assert!(count["count"].as_u64().unwrap() >= 1);

    // clear_events 无过滤且 all=false → 错误
    let (is_err, err) = h.call("clear_events", json!({})).await;
    assert!(is_err);
    assert_eq!(err["code"], "VALIDATION_FAILED");

    // 导出事件
    let (is_err, export) = h
        .call("export_events", json!({"service_id": service_id}))
        .await;
    assert!(!is_err, "{:?}", export);
    assert_eq!(export["schemaVersion"], 1);
    assert!(!export["items"].as_array().unwrap().is_empty());

    // 场景：创建/激活/克隆
    let (is_err, scen) = h
        .call(
            "create_scenario",
            json!({"service_id": service_id, "name": "fail"}),
        )
        .await;
    assert!(!is_err, "{:?}", scen);
    let scen_id = scen["id"].as_str().unwrap().to_string();
    let (is_err, activated) = h
        .call(
            "activate_scenario",
            json!({"service_id": service_id, "scenario_id": scen_id}),
        )
        .await;
    assert!(!is_err, "{:?}", activated);
    assert_eq!(activated["activeScenarioId"], scen_id);
    let (is_err, cloned) = h
        .call(
            "clone_scenario",
            json!({"source_scenario_id": activated["activeScenarioId"], "name": "copy", "include_rules": true}),
        )
        .await;
    assert!(!is_err, "{:?}", cloned);
    assert_eq!(cloned["name"], "copy");

    // 录制事件 → 新建规则预览
    let event_id = items["items"][0]["id"].as_str().unwrap().to_string();
    let (is_err, preview) = h
        .call(
            "convert_event_to_rule",
            json!({
                "event_id": event_id,
                "target": {"type": "new_rule", "name": "from-event", "url_pattern": "/from-event"},
                "apply": true
            }),
        )
        .await;
    assert!(!is_err, "{:?}", preview);
    assert_eq!(preview["applied"], true);
    assert_eq!(preview["response"]["status"], 200);
    assert_eq!(preview["rule"]["source"], "recorded");
    // 日志中不得出现 Authorization 原始值
    let preview_text = preview.to_string();
    assert!(!preview_text.contains("Bearer t0ken"));

    // 清空（all=true）
    let (is_err, cleared) = h.call("clear_events", json!({"all": true})).await;
    assert!(!is_err);
    assert!(cleared["deleted"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn mcp_settings_nacos_import_export_and_restart() {
    let h = McpHarness::new().await;
    let (is_err, status) = h.call("get_runtime_status", json!({})).await;
    assert!(!is_err, "{:?}", status);
    assert_eq!(status["servicesTotal"], 0);
    assert!(status["mcp"]["running"].is_boolean());

    // rawMode 无确认 → 校验失败
    let (is_err, err) = h
        .call(
            "update_settings",
            json!({"redaction": {"rawMode": true, "rawModeAcknowledged": false}}),
        )
        .await;
    assert!(is_err);
    assert_eq!(err["code"], "VALIDATION_FAILED");
    let (is_err, settings) = h
        .call(
            "update_settings",
            json!({"redaction": {"rawMode": true, "rawModeAcknowledged": true}}),
        )
        .await;
    assert!(!is_err, "{:?}", settings);
    assert_eq!(settings["redaction"]["rawMode"], true);

    // Nacos 护栏经 MCP 同样生效（isError + 稳定错误码）
    let (is_err, conn) = h
        .call(
            "upsert_nacos_connection",
            json!({
                "key": "prod", "name": "prod", "server_addr": "http://127.0.0.1:8848",
                "environment": "prod", "auth_mode": "none"
            }),
        )
        .await;
    assert!(!is_err, "{:?}", conn);
    let connection_id = conn["id"].as_str().unwrap().to_string();
    let (is_err, svc) = h
        .call(
            "create_service",
            json!({
                "name": "s", "listen_addr": "127.0.0.1:0",
                "nacos_register": {
                    "enabled": true,
                    "connection_id": connection_id,
                    "service_name": "b-service",
                    "advertise_ip": "127.0.0.1",
                    "allow_shared_target": true
                }
            }),
        )
        .await;
    assert!(is_err);
    assert_eq!(svc["code"], "NACOS_PRODUCTION_BLOCKED");

    // 导出/导入配置（工具层）
    let (is_err, plain_svc) = h
        .call(
            "create_service",
            json!({"key":"exp", "name":"exp", "listen_addr":"127.0.0.1:0"}),
        )
        .await;
    assert!(!is_err, "{:?}", plain_svc);
    let (is_err, exported) = h.call("export_config", json!({})).await;
    assert!(!is_err, "{:?}", exported);
    assert!(
        exported["content"]
            .as_str()
            .unwrap()
            .contains("schemaVersion: 1")
    );
    let (is_err, report) = h
        .call(
            "import_config",
            json!({"content": exported["content"].as_str().unwrap()}),
        )
        .await;
    assert!(!is_err, "{:?}", report);
    assert_eq!(report["dryRun"], true);

    // restart_service
    let service_id = plain_svc["id"].as_str().unwrap().to_string();
    let (is_err, started) = h
        .call("start_service", json!({"service_id": service_id}))
        .await;
    assert!(!is_err, "{:?}", started);
    let old_bound = started["boundAddr"].as_str().unwrap().to_string();
    let (is_err, restarted) = h
        .call("restart_service", json!({"service_id": service_id}))
        .await;
    assert!(!is_err, "{:?}", restarted);
    assert_eq!(restarted["running"], true);
    assert!(restarted["boundAddr"].is_string());
    let _ = old_bound;
}

#[tokio::test]
async fn mcp_requires_mode_choice_flow_and_revision_conflict() {
    let h = McpHarness::new().await;
    let (_, svc) = h
        .call(
            "create_service",
            json!({"name":"legacy", "listen_addr":"127.0.0.1:0"}),
        )
        .await;
    let service_id = svc["id"].as_str().unwrap().to_string();
    let (_, rule) = h
        .call(
            "create_rule",
            json!({"service_id": service_id, "url_pattern": "/legacy", "mock_response": "{}", "enabled": false}),
        )
        .await;
    let rule_id = rule["id"].as_str().unwrap().to_string();
    // 模拟旧数据迁移标记
    let mut saved = h.control.get_rule(&rule_id).await.unwrap();
    saved.requires_mode_choice = true;
    h.control.repo.save_rule(&saved).await.unwrap();

    let (is_err, err) = h
        .call(
            "set_rule_enabled",
            json!({"rule_id": rule_id, "enabled": true}),
        )
        .await;
    assert!(is_err);
    assert_eq!(err["code"], "RULE_REQUIRES_MODE_CHOICE");

    let (is_err, after_mode) = h
        .call(
            "set_rule_mode",
            json!({"rule_id": rule_id, "mode": "record"}),
        )
        .await;
    assert!(!is_err, "{:?}", after_mode);
    assert_eq!(after_mode["requiresModeChoice"], false);
    assert_eq!(after_mode["mode"], "record");
    // 新增的 mock_and_record 模式也可通过 MCP 选择
    let (is_err, after_mar) = h
        .call(
            "set_rule_mode",
            json!({"rule_id": rule_id, "mode": "mock_and_record"}),
        )
        .await;
    assert!(!is_err, "{:?}", after_mar);
    assert_eq!(after_mar["mode"], "mock_and_record");
    let (is_err, enabled) = h
        .call(
            "set_rule_enabled",
            json!({"rule_id": rule_id, "enabled": true}),
        )
        .await;
    assert!(!is_err, "{:?}", enabled);

    // 旧 expected_revision → REVISION_CONFLICT
    let (is_err, err) = h
        .call(
            "update_rule",
            json!({"rule_id": rule_id, "priority": 5, "expected_revision": 0}),
        )
        .await;
    assert!(is_err);
    assert_eq!(err["code"], "REVISION_CONFLICT");
    assert!(err["details"]["currentRevision"].as_u64().unwrap() > 0);
}
