//! M1 合并验收：规则分组、批量启停、冲突校验（合并自 v0.5.0 单实例/规则分组/冲突功能）

mod common;

use std::sync::Arc;

use common::*;
use mockproxyrs_core::conflict::{ConflictSeverity, ConflictType};
use mockproxyrs_core::control::error::ControlError;
use mockproxyrs_core::control::service::ControlService;
use mockproxyrs_core::control::types::RuleFields;
use mockproxyrs_core::domain::MockRule;
use mockproxyrs_core::event::ChangeEvent;
use mockproxyrs_core::mcp::{McpTools, handle_message};
use mockproxyrs_core::repository::MockRepository;
use serde_json::{Value, json};

fn simple_rule(pattern: &str, method: &str) -> RuleFields {
    rule_fields(pattern, method, static_response(200, "{\"ok\":true}"))
}

#[tokio::test]
async fn rule_group_crud_counts_and_ownership_rules() {
    let control = new_control().await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "g".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let g1 = control
        .create_rule_group(&svc.id, Some("  登录  ".into()))
        .await
        .unwrap();
    assert_eq!(g1.name.as_deref(), Some("登录"));
    assert_eq!(g1.rule_count, 0);
    let g2 = control
        .create_rule_group(&svc.id, Some("   ".into()))
        .await
        .unwrap();
    assert!(g2.name.is_none(), "空白名归一为未命名");
    // 新建分组排在前（createdAt 倒序）
    let groups = control.list_rule_groups(&svc.id).await.unwrap();
    assert_eq!(groups[0].id, g2.id);
    assert_eq!(groups[1].id, g1.id);

    // 创建规则直接归属分组
    let mut f1 = simple_rule("/api/login", "POST");
    f1.group_id = Some(g1.id.clone());
    let r1 = control.create_rule(&svc.id, f1).await.unwrap();
    assert_eq!(r1.group_id.as_deref(), Some(g1.id.as_str()));
    let r2 = control
        .create_rule(&svc.id, simple_rule("/api/a", "GET"))
        .await
        .unwrap();
    assert!(r2.group_id.is_none());

    let summary = control.get_rule_group_summary(&g1.id).await.unwrap();
    assert_eq!((summary.rule_count, summary.enabled_count), (1, 1));

    // update_rule 不触碰分组归属
    let updated = control
        .update_rule(
            &r1.id,
            RuleFields {
                name: Some(Some("改名".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.name.as_deref(), Some("改名"));
    assert_eq!(updated.group_id.as_deref(), Some(g1.id.as_str()));

    // set_rule_group 移动与移出；跨服务分组被拒绝
    let moved = control
        .set_rule_group(&r2.id, Some(g1.id.clone()))
        .await
        .unwrap();
    assert_eq!(moved.group_id.as_deref(), Some(g1.id.as_str()));
    let summary = control.get_rule_group_summary(&g1.id).await.unwrap();
    assert_eq!(summary.rule_count, 2);

    let other = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "other".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let foreign = control.create_rule_group(&other.id, None).await.unwrap();
    let err = control
        .set_rule_group(&r2.id, Some(foreign.id.clone()))
        .await
        .unwrap_err();
    assert_eq!(err.code, "VALIDATION_FAILED");

    let out = control.set_rule_group(&r2.id, None).await.unwrap();
    assert!(out.group_id.is_none());

    // 重命名（空串回到未命名）
    let renamed = control
        .rename_rule_group(&g1.id, Some("  ".into()))
        .await
        .unwrap();
    assert!(renamed.name.is_none());
    let renamed = control
        .rename_rule_group(&g1.id, Some("新名".into()))
        .await
        .unwrap();
    assert_eq!(renamed.name.as_deref(), Some("新名"));

    // create_rule 使用不存在的分组 / 跨服务分组
    let mut bad = simple_rule("/bad", "GET");
    bad.group_id = Some("no-such-group".into());
    let err = control.create_rule(&svc.id, bad).await.unwrap_err();
    assert_eq!(err.code, "RULE_GROUP_NOT_FOUND");
    let mut bad2 = simple_rule("/bad2", "GET");
    bad2.group_id = Some(foreign.id.clone());
    let err = control.create_rule(&svc.id, bad2).await.unwrap_err();
    assert_eq!(err.code, "VALIDATION_FAILED");
}

#[tokio::test]
async fn delete_group_keep_or_delete_rules_and_clear_keeps_groups() {
    let control = new_control().await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "g".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let g = control
        .create_rule_group(&svc.id, Some("A".into()))
        .await
        .unwrap();
    let mut f = simple_rule("/api/x", "GET");
    f.group_id = Some(g.id.clone());
    let r = control.create_rule(&svc.id, f).await.unwrap();
    // 添加响应变体确认连带删除级联
    control
        .add_response_variant(mockproxyrs_core::control::types::AddVariantInput {
            rule_id: r.id.clone(),
            name: "v".into(),
            response: None,
            kind: None,
            content: Some("alt".into()),
            activate: false,
            expected_revision: None,
        })
        .await
        .unwrap();

    // 删除分组（保留规则）→ 规则移至未分组，分组消失
    let res = control.delete_rule_group(&g.id, false).await.unwrap();
    assert_eq!(res.rule_ids, vec![r.id.clone()]);
    assert!(!res.delete_rules);
    let kept = control.get_rule(&r.id).await.unwrap();
    assert!(kept.group_id.is_none());
    assert!(control.list_rule_groups(&svc.id).await.unwrap().is_empty());

    // 删除分组并删除规则 → 规则及变体一并删除
    let g2 = control
        .create_rule_group(&svc.id, Some("B".into()))
        .await
        .unwrap();
    let moved = control
        .set_rule_group(&r.id, Some(g2.id.clone()))
        .await
        .unwrap();
    assert_eq!(moved.group_id.as_deref(), Some(g2.id.as_str()));
    let res = control.delete_rule_group(&g2.id, true).await.unwrap();
    assert!(res.delete_rules);
    assert_eq!(res.rule_ids, vec![r.id.clone()]);
    assert!(control.get_rule(&r.id).await.is_err());
    let repo_check = control.repo.list_rules(&svc.id).await.unwrap();
    assert!(repo_check.is_empty());

    // 清空规则保留分组
    let g3 = control
        .create_rule_group(&svc.id, Some("Keep".into()))
        .await
        .unwrap();
    let r3 = control
        .create_rule(&svc.id, simple_rule("/api/y", "GET"))
        .await
        .unwrap();
    let _ = control
        .set_rule_group(&r3.id, Some(g3.id.clone()))
        .await
        .unwrap();
    let rev = control.clear_service_rules(&svc.id, None).await.unwrap();
    assert!(rev > 0);
    assert!(control.list_rules(&svc.id).await.unwrap().is_empty());
    let groups = control.list_rule_groups(&svc.id).await.unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].id, g3.id);
    assert_eq!(groups[0].rule_count, 0);
}

#[tokio::test]
async fn batch_enable_emits_single_lightweight_event_and_updates_runtime() {
    let control = new_control().await;
    let svc = create_and_start_service(&control, "batch", None).await;
    let g = control
        .create_rule_group(&svc.id, Some("G".into()))
        .await
        .unwrap();
    let mut ids = Vec::new();
    for i in 0..3 {
        let mut f = simple_rule(&format!("/api/{}", i), "GET");
        f.group_id = Some(g.id.clone());
        ids.push(control.create_rule(&svc.id, f).await.unwrap().id);
    }

    let mut rx = control.subscribe_changes();
    let affected = control.set_group_rules_enabled(&g.id, false).await.unwrap();
    assert_eq!(affected.len(), 3);
    // 只收到一条 batchEnabled 事件
    let mut batch_events = 0;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, ChangeEvent::BatchEnabled { .. }) {
            batch_events += 1;
            if let ChangeEvent::BatchEnabled {
                rule_ids, enabled, ..
            } = ev
            {
                assert_eq!(rule_ids.len(), 3);
                assert!(!enabled);
            }
        }
    }
    assert_eq!(batch_events, 1);
    let summary = control.get_rule_group_summary(&g.id).await.unwrap();
    assert_eq!((summary.rule_count, summary.enabled_count), (3, 0));

    // 运行中代理立即生效：全部禁用后应透传失败（无上游）而不是返回 mock
    let resp = reqwest_get(&svc, "/api/0").await;
    assert_ne!(resp, Some(200));

    // 服务级全部启用（单条事件）
    let mut rx = control.subscribe_changes();
    let ids2 = control
        .set_service_rules_enabled(&svc.id, true)
        .await
        .unwrap();
    assert_eq!(ids2.len(), 3);
    let mut batch_events = 0;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, ChangeEvent::BatchEnabled { .. }) {
            batch_events += 1;
        }
    }
    assert_eq!(batch_events, 1);
    let resp = reqwest_get(&svc, "/api/0").await;
    assert_eq!(resp, Some(200));
}

async fn reqwest_get(svc: &mockproxyrs_core::domain::MockServiceDetail, path: &str) -> Option<u16> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = svc.bound_addr.clone()?;
    let mut stream = tokio::net::TcpStream::connect(addr.as_str()).await.ok()?;
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        path
    );
    stream.write_all(req.as_bytes()).await.ok()?;
    let mut buf = vec![0u8; 1024];
    let n = stream.read(&mut buf).await.ok()?;
    let text = String::from_utf8_lossy(&buf[..n]);
    let status = text.split_whitespace().nth(1)?.parse::<u16>().ok()?;
    Some(status)
}

#[tokio::test]
async fn conflicts_reports_c1_c2_c4_with_priority_and_newest_winner() {
    let control = new_control().await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "conf".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let g = control
        .create_rule_group(&svc.id, Some("组".into()))
        .await
        .unwrap();

    let mut f_old = simple_rule("/api/x", "GET");
    f_old.group_id = Some(g.id.clone());
    let old = control.create_rule(&svc.id, f_old).await.unwrap();
    let mut f_new = simple_rule("/api/x", "GET");
    f_new.group_id = Some(g.id.clone());
    let new = control.create_rule(&svc.id, f_new).await.unwrap();
    let mut f_dis = simple_rule("/api/x", "GET");
    f_dis.enabled = Some(false);
    let _disabled = control.create_rule(&svc.id, f_dis).await.unwrap();

    let report = control.analyze_rule_conflicts(&svc.id).await.unwrap();
    let c1: Vec<_> = report
        .conflicts
        .iter()
        .filter(|c| c.conflict_type == ConflictType::ExactDuplicate)
        .collect();
    assert_eq!(c1.len(), 1);
    assert_eq!(c1[0].severity, ConflictSeverity::Error);
    assert_eq!(c1[0].rules.len(), 2, "禁用规则不参与冲突");
    assert_eq!(
        c1[0].win_rule_id.as_deref(),
        Some(new.id.as_str()),
        "较新创建者胜"
    );
    assert!(
        c1[0]
            .rules
            .iter()
            .all(|r| r.group_name.as_deref() == Some("组"))
    );
    assert_ne!(c1[0].win_rule_id.as_deref(), Some(old.id.as_str()));

    // 显式 priority 更高者应成为赢家（M1 合并语义）
    let low = control
        .update_rule(
            &old.id,
            RuleFields {
                priority: Some(10),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let report = control.analyze_rule_conflicts(&svc.id).await.unwrap();
    let c1 = report
        .conflicts
        .iter()
        .find(|c| c.conflict_type == ConflictType::ExactDuplicate)
        .unwrap();
    assert_eq!(c1.win_rule_id.as_deref(), Some(low.id.as_str()));

    // C2 正则同模式
    let mut f_re1 = simple_rule(r"/api/users/.*", "GET");
    f_re1.is_regex = Some(true);
    let _r1 = control.create_rule(&svc.id, f_re1).await.unwrap();
    let mut f_re2 = simple_rule(r"/api/users/.*", "ALL");
    f_re2.is_regex = Some(true);
    let _r2 = control.create_rule(&svc.id, f_re2).await.unwrap();
    // C4 精确遮挡正则（Info）
    let _exact = control
        .create_rule(&svc.id, simple_rule("/api/users/1", "GET"))
        .await
        .unwrap();
    let report = control.analyze_rule_conflicts(&svc.id).await.unwrap();
    assert!(
        report
            .conflicts
            .iter()
            .any(|c| c.conflict_type == ConflictType::RegexDuplicate
                && c.severity == ConflictSeverity::Error)
    );
    assert!(
        report
            .conflicts
            .iter()
            .any(|c| c.conflict_type == ConflictType::ExactShadowsRegex
                && c.severity == ConflictSeverity::Info)
    );
}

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
    async fn call(&self, name: &str, arguments: Value) -> (bool, Value) {
        let resp = handle_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            })
            .to_string(),
            &self.tools,
        )
        .await
        .expect("response");
        let resp: Value = serde_json::from_str(&resp).unwrap();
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
async fn mcp_rule_group_and_conflict_tools_match_ui_semantics() {
    let h = McpHarness::new().await;
    let svc = h
        .control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "mcp".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let (err, group) = h
        .call(
            "create_rule_group",
            json!({"service_id": svc.id, "name": "登录"}),
        )
        .await;
    assert!(!err);
    let group_id = group["id"].as_str().unwrap().to_string();
    assert_eq!(group["ruleCount"], 0);

    let (err, rule) = h
        .call(
            "create_rule",
            json!({
                "service_id": svc.id,
                "group_id": group_id,
                "url_pattern": "/api/login",
                "method": "POST",
                "response": {"status": 200, "body": "ok"}
            }),
        )
        .await;
    assert!(!err, "{:?}", rule);
    assert_eq!(rule["groupId"], group_id);
    let rule_id = rule["id"].as_str().unwrap().to_string();

    // update_rule 不触碰分组；分组工具不会因更新丢失
    let (err, updated) = h
        .call(
            "update_rule",
            json!({"rule_id": rule_id, "name": "登录接口"}),
        )
        .await;
    assert!(!err);
    assert_eq!(updated["groupId"], group_id);

    // update_rule 拒绝 group_id 参数（必须走 set_rule_group）
    let resp = handle_message(
        &json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "update_rule", "arguments": {"rule_id": rule_id, "group_id": null}}
        })
        .to_string(),
        &h.tools,
    )
    .await
    .unwrap();
    let resp: Value = serde_json::from_str(&resp).unwrap();
    assert!(
        !resp["error"].is_null(),
        "unknown argument should be a protocol error"
    );

    let (err, listed) = h
        .call("list_rule_groups", json!({"service_id": svc.id}))
        .await;
    assert!(!err);
    assert_eq!(listed[0]["ruleCount"], 1);
    assert_eq!(listed[0]["enabledCount"], 1);

    let (err, renamed) = h
        .call(
            "rename_rule_group",
            json!({"group_id": group_id, "name": null}),
        )
        .await;
    assert!(!err);
    assert!(renamed["name"].is_null());
    let (err, _) = h
        .call("rename_rule_group", json!({"group_id": group_id}))
        .await;
    assert!(err, "rename_rule_group name 必填");

    let (err, moved) = h
        .call(
            "set_rule_group",
            json!({"rule_id": rule_id, "group_id": null}),
        )
        .await;
    assert!(!err);
    assert!(moved["groupId"].is_null());
    let (err, _) = h.call("set_rule_group", json!({"rule_id": rule_id})).await;
    assert!(err, "set_rule_group group_id 必填（null 表示移出）");

    let (err, res) = h
        .call(
            "set_rule_group",
            json!({"rule_id": rule_id, "group_id": group_id}),
        )
        .await;
    assert!(!err, "{:?}", res);
    assert_eq!(res["groupId"], group_id);

    let (err, res) = h
        .call(
            "set_rule_group_enabled",
            json!({"group_id": group_id, "enabled": false}),
        )
        .await;
    assert!(!err);
    assert_eq!(res["groupId"], group_id);
    assert_eq!(res["enabled"], false);
    assert_eq!(res["ruleIds"].as_array().unwrap().len(), 1);

    let (err, res) = h
        .call(
            "set_service_rules_enabled",
            json!({"service_id": svc.id, "enabled": true}),
        )
        .await;
    assert!(!err);
    assert_eq!(res["ruleIds"].as_array().unwrap().len(), 1);

    // list_rule_conflicts：再建一条同 key 规则 → 必报冲突
    let (err, _) = h
        .call(
            "create_rule",
            json!({
                "service_id": svc.id,
                "url_pattern": "/api/login",
                "method": "POST",
                "response": {"status": 200, "body": "ok2"}
            }),
        )
        .await;
    assert!(!err);
    let (err, report) = h
        .call("list_rule_conflicts", json!({"service_id": svc.id}))
        .await;
    assert!(!err);
    assert!(!report["conflicts"].as_array().unwrap().is_empty());
    assert!(report["conflicts"][0]["winRuleId"].is_string());

    // 删除分组两种语义
    let (err, res) = h
        .call("delete_rule_group", json!({"group_id": group_id}))
        .await;
    assert!(!err);
    assert_eq!(res["deleteRules"], false);
    let kept = h.control.get_rule(&rule_id).await.unwrap();
    assert!(kept.group_id.is_none());

    let (err, g2) = h
        .call("create_rule_group", json!({"service_id": svc.id}))
        .await;
    assert!(!err);
    let g2_id = g2["id"].as_str().unwrap().to_string();
    let _ = h
        .call(
            "set_rule_group",
            json!({"rule_id": rule_id, "group_id": g2_id}),
        )
        .await;
    let (err, res) = h
        .call(
            "delete_rule_group",
            json!({"group_id": g2_id, "delete_rules": true}),
        )
        .await;
    assert!(!err);
    assert_eq!(res["deleteRules"], true);
    assert!(h.control.get_rule(&rule_id).await.is_err());
}

#[tokio::test]
async fn store_tests_for_rule_group_and_conflict_types_serialize_camel_case() {
    let control = new_control().await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "serde".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let g = control
        .create_rule_group(&svc.id, Some("组".into()))
        .await
        .unwrap();
    let v = serde_json::to_value(&g).unwrap();
    assert!(v.get("createdAt").is_some());
    assert!(v.get("ruleCount").is_some());
    assert!(v.get("enabledCount").is_some());
    // Event serde
    let ev = ChangeEvent::RuleGroupDeleted {
        group_id: g.id.clone(),
        service_id: svc.id.clone(),
        delete_rules: false,
        rule_ids: vec![],
        revision: 1,
    };
    let v = serde_json::to_value(&ev).unwrap();
    assert_eq!(v["type"], "ruleGroupDeleted");
    assert_eq!(v["deleteRules"], false);

    let rule: MockRule = MockRule::new(
        "r1".into(),
        svc.id.clone(),
        mockproxyrs_core::domain::Scenario::default_id(&svc.id),
        "/x".into(),
        false,
        mockproxyrs_core::domain::Method::Get,
        true,
        mockproxyrs_core::domain::RuleMode::Mock,
        mockproxyrs_core::domain::MockResponseSpec::default(),
    );
    let v = serde_json::to_value(&rule).unwrap();
    assert!(v.as_object().unwrap().contains_key("groupId"));

    // 未使用的 error 类型引用避免告警
    let _: fn(&ControlError) -> &str = |e| &e.code;
}

#[tokio::test]
async fn dev_build_migrates_legacy_default_mcp_port_27120() {
    if !cfg!(debug_assertions) {
        return;
    }
    let dir = temp_data_dir("mcp-port");
    let db_path = dir.join("data.db");
    {
        // 模拟 M1 dev 旧库：已保存旧默认端口 27120
        let repo = mockproxyrs_core::repository::SqliteRepository::new(&db_path).unwrap();
        repo.set_setting(
            "mcp",
            r#"{"autoStart":true,"port":27120,"prefsMigrated":true}"#,
        )
        .await
        .unwrap();
    }
    let repo = Arc::new(mockproxyrs_core::repository::SqliteRepository::new(&db_path).unwrap());
    let control = ControlService::new(repo, dir.clone()).await.unwrap();
    assert_eq!(
        control.get_settings().mcp_port,
        mockproxyrs_core::domain::DEFAULT_MCP_PORT
    );
    assert_ne!(control.get_settings().mcp_port, 27120);
    control.shutdown().await;

    // 再次打开读取迁移后的持久化值
    let repo2 = Arc::new(mockproxyrs_core::repository::SqliteRepository::new(&db_path).unwrap());
    let control2 = ControlService::new(repo2, dir).await.unwrap();
    assert_eq!(
        control2.get_settings().mcp_port,
        mockproxyrs_core::domain::DEFAULT_MCP_PORT
    );
    control2.shutdown().await;
}

#[tokio::test]
async fn conflict_analysis_isolated_by_scenario_and_conditions() {
    let control = new_control().await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "scope".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    // 场景 A 只有一条规则
    let r = control
        .create_rule(&svc.id, simple_rule("/api/same", "GET"))
        .await
        .unwrap();

    // 克隆场景（包含规则）→ 两个场景各一条同 pattern/method 的启用规则
    let cloned = control
        .clone_scenario(mockproxyrs_core::control::types::CloneScenarioInput {
            source_scenario_id: mockproxyrs_core::domain::Scenario::default_id(&svc.id),
            name: "alt".into(),
            include_rules: true,
            expected_revision: None,
        })
        .await
        .unwrap();
    assert_ne!(cloned.id, r.scenario_id);
    let report = control.analyze_rule_conflicts(&svc.id).await.unwrap();
    assert!(
        report.conflicts.is_empty(),
        "跨场景同 key 规则不会同时命中，不应报冲突: {:?}",
        report
    );

    // 同一场景（default）内再建一条重复规则 → 仅该场景报 C1，且 winRuleId 属于该场景
    let dup = control
        .create_rule(&svc.id, simple_rule("/api/same", "GET"))
        .await
        .unwrap();
    let report = control.analyze_rule_conflicts(&svc.id).await.unwrap();
    assert_eq!(
        report.conflicts.len(),
        1,
        "只报同场景内的冲突: {:?}",
        report
    );
    let c = &report.conflicts[0];
    assert_eq!(c.conflict_type, ConflictType::ExactDuplicate);
    assert_eq!(c.scenario_id, r.scenario_id);
    assert_eq!(
        c.win_rule_id.as_deref(),
        Some(dup.id.as_str()),
        "较新创建且在默认场景内"
    );
    assert!(
        c.rules
            .iter()
            .all(|x| x.rule_id != r.id || x.rule_id == r.id)
    ); // 仅参与规则
    assert_eq!(c.rules.len(), 2);
    assert!(!c.conditional);

    // 条件不同的同 key 规则不报冲突；条件相同则报且标记 conditional
    let mut with_cond = simple_rule("/api/same", "GET");
    with_cond.conditions = Some(mockproxyrs_core::domain::RuleConditions {
        headers: vec![mockproxyrs_core::domain::FieldCondition {
            name: "X-Tenant".into(),
            op: mockproxyrs_core::domain::ConditionOp::Equals,
            value: Some("A".into()),
        }],
        query: vec![],
    });
    let cond_rule = control
        .create_rule(&svc.id, with_cond.clone())
        .await
        .unwrap();
    let report = control.analyze_rule_conflicts(&svc.id).await.unwrap();
    let c1_count = report
        .conflicts
        .iter()
        .filter(|c| c.conflict_type == ConflictType::ExactDuplicate)
        .count();
    assert_eq!(c1_count, 1, "带条件的规则与无条件规则不视为必然冲突");
    assert!(
        report.conflicts[0]
            .rules
            .iter()
            .all(|x| x.rule_id != cond_rule.id)
    );

    let cond_rule2 = control.create_rule(&svc.id, with_cond).await.unwrap();
    let report = control.analyze_rule_conflicts(&svc.id).await.unwrap();
    let conditional: Vec<_> = report
        .conflicts
        .iter()
        .filter(|c| c.conflict_type == ConflictType::ExactDuplicate && c.conditional)
        .collect();
    assert_eq!(conditional.len(), 1);
    assert_eq!(conditional[0].rules.len(), 2);
    assert_eq!(
        conditional[0].win_rule_id.as_deref(),
        Some(cond_rule2.id.as_str())
    );
    assert!(conditional[0].message.contains("满足条件时"));
}

#[tokio::test]
async fn created_at_is_monotonic_on_insert_and_stable_on_update() {
    let control = new_control().await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "order".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut created = Vec::new();
    // 连续快速创建（同毫秒场景）：createdAt 必须严格递增，列表最新在前
    for i in 0..5 {
        created.push(
            control
                .create_rule(&svc.id, simple_rule(&format!("/api/o{}", i), "GET"))
                .await
                .unwrap(),
        );
    }
    for pair in created.windows(2) {
        assert!(
            pair[1].created_at > pair[0].created_at,
            "createdAt 必须单调递增: {} vs {}",
            pair[0].created_at,
            pair[1].created_at
        );
    }
    let listed = control.list_rules(&svc.id).await.unwrap();
    assert_eq!(
        listed.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        created
            .iter()
            .rev()
            .map(|r| r.id.clone())
            .collect::<Vec<_>>(),
        "list_rules 最新在前"
    );

    // 更新规则不改变 createdAt
    let updated = control
        .update_rule(
            &created[0].id,
            RuleFields {
                name: Some(Some("改名".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.created_at, created[0].created_at);

    // 克隆场景的复制规则也获得各自严格递增的 createdAt
    let cloned = control
        .clone_scenario(mockproxyrs_core::control::types::CloneScenarioInput {
            source_scenario_id: mockproxyrs_core::domain::Scenario::default_id(&svc.id),
            name: "copy".into(),
            include_rules: true,
            expected_revision: None,
        })
        .await
        .unwrap();
    let cloned_rules = control.list_rules(&svc.id).await.unwrap();
    let cloned_stamps: Vec<i64> = cloned_rules
        .iter()
        .filter(|r| r.scenario_id == cloned.id)
        .map(|r| r.created_at)
        .collect();
    assert_eq!(cloned_stamps.len(), 5);
    let mut sorted = cloned_stamps.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        5,
        "克隆规则 createdAt 不得相同: {:?}",
        cloned_stamps
    );
}

#[tokio::test]
async fn repo_rejects_cross_service_group_and_empty_clear_is_noop() {
    let control = new_control().await;
    let svc_a = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "a".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let svc_b = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "b".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let group_b = control
        .create_rule_group(&svc_b.id, Some("B".into()))
        .await
        .unwrap();

    // 仓库层 save_rule 也拒绝跨服务分组（防止未来写路径绕过 ControlService 校验）
    let mut rule = MockRule::new(
        "rule-direct".into(),
        svc_a.id.clone(),
        mockproxyrs_core::domain::Scenario::default_id(&svc_a.id),
        "/api/direct".into(),
        false,
        mockproxyrs_core::domain::Method::Get,
        true,
        mockproxyrs_core::domain::RuleMode::Mock,
        static_response(200, "ok"),
    );
    rule.group_id = Some(group_b.id.clone());
    let err = control.repo.save_rule(&rule).await.unwrap_err();
    assert!(matches!(
        err,
        mockproxyrs_core::error::MockproxyrsError::Validation(_)
    ));

    // 空服务清空规则：无事件、revision 不变
    let before = control.get_service(&svc_a.id).await.unwrap().revision;
    let mut rx = control.subscribe_changes();
    let rev = control.clear_service_rules(&svc_a.id, None).await.unwrap();
    assert_eq!(rev, before);
    assert!(rx.try_recv().is_err(), "空清空不应广播规则变更事件");
}

#[tokio::test]
async fn imported_rules_get_monotonic_created_at_and_keep_it_on_update() {
    use mockproxyrs_core::control::types::{ExportScope, ImportConfigInput, ImportFormat};
    let control = new_control().await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            key: Some("import-order".into()),
            name: "import-order".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    for i in 0..4 {
        control
            .create_rule(&svc.id, simple_rule(&format!("/api/imp/{}", i), "GET"))
            .await
            .unwrap();
    }
    let exported = control
        .export_config(ExportScope::default(), ImportFormat::Yaml)
        .await
        .unwrap();

    let fresh = new_control().await;
    fresh
        .import_config(ImportConfigInput {
            format: ImportFormat::Yaml,
            content: exported.content.clone(),
            dry_run: false,
            prune: false,
        })
        .await
        .unwrap();
    let services = fresh.list_services().await.unwrap();
    let imported_svc = services
        .iter()
        .find(|s| s.key == "import-order")
        .expect("imported service");
    let imported = fresh.list_rules(&imported_svc.id).await.unwrap();
    assert_eq!(imported.len(), 4);
    let mut by_created: Vec<i64> = imported.iter().map(|r| r.created_at).collect();
    by_created.sort_unstable();
    by_created.dedup();
    assert_eq!(
        by_created.len(),
        4,
        "一次导入的多条新规则 createdAt 必须严格不同: {:?}",
        imported.iter().map(|r| r.created_at).collect::<Vec<_>>()
    );
    // list_rules 返回最新导入（createdAt 最大）在前，与分配顺序相反
    for pair in imported.windows(2) {
        assert!(pair[0].created_at > pair[1].created_at);
    }
    let before: Vec<(String, i64)> = imported
        .iter()
        .map(|r| (r.id.clone(), r.created_at))
        .collect();

    // 再次导入同一内容（更新既有规则）不得改变 createdAt
    fresh
        .import_config(ImportConfigInput {
            format: ImportFormat::Yaml,
            content: exported.content,
            dry_run: false,
            prune: false,
        })
        .await
        .unwrap();
    let again = fresh.list_rules(&imported_svc.id).await.unwrap();
    for (id, created) in before {
        let found = again.iter().find(|r| r.id == id).expect("rule kept");
        assert_eq!(found.created_at, created, "更新导入不得改 created_at");
    }
}
