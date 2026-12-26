//! M1 代理运行时验收测试（结构化响应/匹配/场景/故障/录制）

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use hyper::Response;

use common::*;
use mockproxyrs_core::control::types::{CloneScenarioInput, RuleFields};
use mockproxyrs_core::domain::{
    BodyEncoding, Charset, EventFilter, EventQuery, FaultConfig, HeaderEntry, MockResponseSpec,
    RuleMode, Scenario, UpstreamConfig,
};

#[tokio::test]
async fn structured_response_headers_charset_and_head() {
    let control = new_control().await;
    let svc = create_and_start_service(&control, "svc", None).await;
    let port = bound_port(&svc);

    let spec = MockResponseSpec {
        kind: mockproxyrs_core::domain::ResponseKind::Static,
        status: 201,
        headers: vec![
            HeaderEntry::new("X-Bank-Code", "0000"),
            HeaderEntry::new("Set-Cookie", "a=1"),
            HeaderEntry::new("Set-Cookie", "b=2"),
        ],
        content_type: Some("application/xml".into()),
        charset: Some(Charset::Gbk),
        body_encoding: BodyEncoding::Text,
        body: "中文".into(),
    };
    let fields = RuleFields {
        url_pattern: Some("/api/x".into()),
        method: Some("ALL".into()),
        response: Some(spec),
        ..Default::default()
    };
    control.create_rule(&svc.id, fields).await.unwrap();

    let resp = send(port, "POST", "/api/x", &[], Some(b"{}"))
        .await
        .unwrap();
    assert_eq!(resp.status, 201);
    assert_eq!(resp.header("x-bank-code"), Some("0000"));
    assert_eq!(resp.header_values("set-cookie").len(), 2);
    let ct = resp.header("content-type").unwrap().to_string();
    assert!(ct.to_lowercase().contains("application/xml"), "ct={}", ct);
    assert!(ct.to_lowercase().contains("charset=gbk"), "ct={}", ct);
    assert_eq!(
        mockproxyrs_core::mock::crypto::decode_charset(&resp.body, "gbk").unwrap(),
        "中文"
    );

    // HEAD：保留 Content-Length，不返回 body
    let head = send(port, "HEAD", "/api/x", &[], None).await.unwrap();
    assert_eq!(head.status, 201);
    assert!(head.body.is_empty());
    assert_eq!(head.declared_content_length, Some(4));
}

#[tokio::test]
async fn deterministic_priority_disable_and_conditions() {
    let control = new_control().await;
    let svc = create_and_start_service(&control, "svc", None).await;
    let port = bound_port(&svc);

    let regex = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/api/.*".into()),
                is_regex: Some(true),
                method: Some("GET".into()),
                response: Some(static_response(200, r#"{"rule":"regex"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let exact_all = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/api/users".into()),
                method: Some("ALL".into()),
                response: Some(static_response(200, r#"{"rule":"exact-all"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let exact_get = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/api/users".into()),
                method: Some("GET".into()),
                response: Some(static_response(200, r#"{"rule":"exact-get"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let r = send(port, "GET", "/api/users", &[], None).await.unwrap();
    assert_eq!(r.json()["rule"], "exact-get");
    let r = send(port, "POST", "/api/users", &[], None).await.unwrap();
    assert_eq!(r.json()["rule"], "exact-all");

    // 禁用 exact-get 后匹配 exact-all
    control
        .set_rule_enabled(&exact_get.id, false, None)
        .await
        .unwrap();
    let r = send(port, "GET", "/api/users", &[], None).await.unwrap();
    assert_eq!(r.json()["rule"], "exact-all");

    // 提升 regex 优先级 → 优先于精确匹配
    control
        .update_rule(
            &regex.id,
            RuleFields {
                priority: Some(10),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let r = send(port, "GET", "/api/users", &[], None).await.unwrap();
    assert_eq!(r.json()["rule"], "regex");

    // 条件匹配：header 不满足时不计入命中，且给出 CONDITIONS_NOT_MATCHED
    let cond = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/cond".into()),
                method: Some("GET".into()),
                conditions: Some(mockproxyrs_core::domain::RuleConditions {
                    headers: vec![mockproxyrs_core::domain::FieldCondition {
                        name: "X-Tenant".into(),
                        op: mockproxyrs_core::domain::ConditionOp::Equals,
                        value: Some("t1".into()),
                    }],
                    query: vec![],
                }),
                response: Some(static_response(200, r#"{"rule":"cond"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let r = send(port, "GET", "/cond", &[], None).await.unwrap();
    assert_eq!(r.status, 404);
    assert_eq!(r.json()["error"], "NO_ROUTE");
    let r = send(port, "GET", "/cond", &[("X-Tenant", "t1")], None)
        .await
        .unwrap();
    assert_eq!(r.json()["rule"], "cond");
    let _ = &exact_all;

    // 事件记录：未命中原因与命中原因
    let page = control
        .query_events(EventQuery {
            filter: EventFilter {
                unmatched_reason: Some("CONDITIONS_NOT_MATCHED".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        page.items.len(),
        1,
        "expected one conditions-not-matched event"
    );
    let matched = control
        .query_events(EventQuery {
            filter: EventFilter {
                rule_id: Some(cond.id.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(matched.items.len(), 1);
    assert_eq!(
        matched.items[0].match_reason.as_deref(),
        Some("EXACT_PATH_METHOD")
    );
}

#[tokio::test]
async fn scenarios_activate_and_clone_remaps_variants() {
    let control = new_control().await;
    let svc = create_and_start_service(&control, "svc", None).await;
    let port = bound_port(&svc);

    let default_rule = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/api/a".into()),
                method: Some("GET".into()),
                response: Some(static_response(200, r#"{"env":"default"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let fail_scen = control
        .create_scenario(mockproxyrs_core::control::types::CreateScenarioInput {
            service_id: svc.id.clone(),
            name: "fail".into(),
            expected_revision: None,
        })
        .await
        .unwrap();
    control
        .create_rule(
            &svc.id,
            RuleFields {
                scenario_id: Some(fail_scen.id.clone()),
                url_pattern: Some("/api/a".into()),
                method: Some("GET".into()),
                response: Some(static_response(503, r#"{"env":"fail"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let r = send(port, "GET", "/api/a", &[], None).await.unwrap();
    assert_eq!(r.status, 200);
    let first = control.list_scenarios(&svc.id).await.unwrap();
    assert!(first.iter().any(|s| s.is_active && s.is_default));

    // 激活 fail 场景
    let active = control
        .activate_scenario(&svc.id, &fail_scen.id, None)
        .await
        .unwrap();
    assert_eq!(active.id, fail_scen.id);
    let r = send(port, "GET", "/api/a", &[], None).await.unwrap();
    assert_eq!(r.status, 503);
    assert_eq!(r.json()["env"], "fail");

    // 回退 default
    let default_id = Scenario::default_id(&svc.id);
    control
        .activate_scenario(&svc.id, &default_id, None)
        .await
        .unwrap();
    let r = send(port, "GET", "/api/a", &[], None).await.unwrap();
    assert_eq!(r.status, 200);

    // 在 default 规则上添加变体并选中，再克隆场景（含规则）验证变体重映射
    let rule = control
        .add_response_variant(mockproxyrs_core::control::types::AddVariantInput {
            rule_id: default_rule.id.clone(),
            name: "v-fail".into(),
            response: Some(static_response(418, r#"{"variant":true}"#)),
            kind: None,
            content: None,
            activate: true,
            expected_revision: None,
        })
        .await
        .unwrap();
    let selected = rule.selected_variant_id.clone().expect("variant selected");
    let cloned = control
        .clone_scenario(CloneScenarioInput {
            source_scenario_id: default_id.clone(),
            name: "copy".into(),
            include_rules: true,
            expected_revision: None,
        })
        .await
        .unwrap();
    let cloned_rules = control.list_rules(&svc.id).await.unwrap();
    let cloned_rule = cloned_rules
        .iter()
        .find(|r| r.scenario_id == cloned.id)
        .expect("cloned rule");
    assert_ne!(cloned_rule.id, rule.id);
    assert_eq!(cloned_rule.response_variants.len(), 1);
    assert_ne!(cloned_rule.response_variants[0].id, selected);
    assert_eq!(
        cloned_rule.selected_variant_id.as_deref(),
        Some(cloned_rule.response_variants[0].id.as_str())
    );
    // 默认场景规则仍指向旧变体
    let original = control.get_rule(&rule.id).await.unwrap();
    assert_eq!(
        original.selected_variant_id.as_deref(),
        Some(selected.as_str())
    );
}

#[tokio::test]
async fn record_mode_upstream_and_event_to_variant_replay_gbk_duplicate_cookies() {
    let control = new_control().await;
    let gbk_body = mockproxyrs_core::mock::crypto::encode_charset("中文响应", "gbk").unwrap();
    let gbk_body_clone = gbk_body.clone();
    let (upstream_port, upstream_join) = spawn_http_server(move |_req| {
        Response::builder()
            .status(200)
            .header("content-type", "application/xml;charset=GBK")
            .header("set-cookie", "s=1; Path=/")
            .header("set-cookie", "t=2; Path=/")
            .body(http_body_util::Full::new(hyper::body::Bytes::from(
                gbk_body_clone.clone(),
            )))
            .unwrap()
    })
    .await;
    let svc = create_and_start_service(
        &control,
        "rec-svc",
        Some(UpstreamConfig::Fixed {
            url: format!("http://127.0.0.1:{}", upstream_port),
        }),
    )
    .await;
    let port = bound_port(&svc);
    let rec_rule = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/rec".into()),
                method: Some("GET".into()),
                mode: Some("record".into()),
                response: Some(static_response(200, "{}")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(rec_rule.mode, RuleMode::Record);

    let r = send(port, "GET", "/rec", &[], None).await.unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.body.as_ref(), gbk_body.as_slice());
    assert_eq!(r.header_values("set-cookie").len(), 2);

    // 等待事件写入
    let mut event = None;
    for _ in 0..40 {
        let page = control
            .query_events(EventQuery {
                filter: EventFilter {
                    mode: Some("record".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(e) = page.items.into_iter().next() {
            event = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let event = event.expect("record event");
    assert!(event.is_recording);
    assert_eq!(event.response_body_encoding, BodyEncoding::Base64);
    assert_eq!(event.response_body_charset, Some(Charset::Gbk));
    assert_eq!(
        event
            .response_headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case("set-cookie"))
            .count(),
        2
    );

    // 停止上游，转为变体并回放
    upstream_join.abort();
    let preview = control
        .event_to_rule(mockproxyrs_core::control::types::EventToRuleInput {
            event_id: event.id.clone(),
            service_id: None,
            scenario_id: None,
            target: mockproxyrs_core::control::types::EventRuleTarget::Variant {
                rule_id: rec_rule.id.clone(),
                variant_name: Some("recorded".into()),
            },
            confirm_truncated: false,
            apply: true,
            expected_revision: None,
        })
        .await
        .unwrap();
    assert!(preview.applied);
    let rule = control.get_rule(&rec_rule.id).await.unwrap();
    assert_eq!(rule.response_variants.len(), 1);
    let variant = &rule.response_variants[0];
    assert_eq!(variant.response.body_encoding, BodyEncoding::Base64);
    assert_eq!(variant.response.charset, Some(Charset::Gbk));
    control
        .select_response_variant(&rec_rule.id, Some(&variant.id), None)
        .await
        .unwrap();
    control
        .set_rule_mode(&rec_rule.id, "mock", None)
        .await
        .unwrap();

    let r = send(port, "GET", "/rec", &[], None).await.unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.body.as_ref(), gbk_body.as_slice());
    assert_eq!(r.header_values("set-cookie").len(), 2);
    let ct = r.header("content-type").unwrap();
    assert!(ct.to_lowercase().contains("charset=gbk"), "ct={}", ct);
}

#[tokio::test]
async fn mock_and_record_returns_mock_while_recording_real_upstream() {
    let control = new_control().await;
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_upstream = hits.clone();
    let (upstream_port, upstream_join) = spawn_http_server(move |_req| {
        hits_for_upstream.fetch_add(1, Ordering::SeqCst);
        Response::builder()
            .status(201)
            .header("content-type", "application/json;charset=UTF-8")
            .header("x-real-upstream", "yes")
            .body(http_body_util::Full::new(hyper::body::Bytes::from_static(
                br#"{"real":true}"#,
            )))
            .unwrap()
    })
    .await;
    let svc = create_and_start_service(
        &control,
        "mar-svc",
        Some(UpstreamConfig::Fixed {
            url: format!("http://127.0.0.1:{}", upstream_port),
        }),
    )
    .await;
    let port = bound_port(&svc);
    let rule = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/mar".into()),
                method: Some("GET".into()),
                mode: Some("mock_and_record".into()),
                response: Some(static_response(202, r#"{"mock":true}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(rule.mode, RuleMode::MockAndRecord);

    // 客户端必须收到 Mock 响应，同时真实上游确实被请求
    let r = send(port, "GET", "/mar", &[], None).await.unwrap();
    assert_eq!(r.status, 202);
    assert_eq!(r.json(), serde_json::json!({"mock": true}));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // 事件记录的是真实上游响应，并标记 is_mock / forwarded / is_recording
    let mut event = None;
    for _ in 0..40 {
        let page = control
            .query_events(EventQuery {
                filter: EventFilter {
                    mode: Some("mock_and_record".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(e) = page.items.into_iter().next() {
            event = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let event = event.expect("mock_and_record event");
    assert_eq!(event.mode, Some(RuleMode::MockAndRecord));
    assert!(event.is_mock);
    assert!(event.forwarded);
    assert!(event.is_recording);
    assert_eq!(event.matched_rule_id.as_deref(), Some(rule.id.as_str()));
    assert_eq!(event.response_status, Some(201));
    assert_eq!(event.upstream_status, Some(201));
    assert_eq!(event.response_source.as_deref(), Some("upstream"));
    assert_eq!(event.response_body.as_deref(), Some(r#"{"real":true}"#));
    assert!(
        event
            .response_headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("x-real-upstream") && h.value == "yes")
    );

    // 记录的真实响应可以转为响应变体供后续回放
    let preview = control
        .event_to_rule(mockproxyrs_core::control::types::EventToRuleInput {
            event_id: event.id.clone(),
            service_id: None,
            scenario_id: None,
            target: mockproxyrs_core::control::types::EventRuleTarget::Variant {
                rule_id: rule.id.clone(),
                variant_name: Some("real".into()),
            },
            confirm_truncated: false,
            apply: true,
            expected_revision: None,
        })
        .await
        .unwrap();
    assert!(preview.applied);
    let updated = control.get_rule(&rule.id).await.unwrap();
    let variant = updated
        .response_variants
        .iter()
        .find(|v| v.name == "real")
        .expect("recorded variant");
    assert_eq!(variant.response.status, 201);
    assert_eq!(variant.response.body, r#"{"real":true}"#);

    upstream_join.abort();
}

#[tokio::test]
async fn mock_and_record_script_mock_and_upstream_failures_fallback_to_mock() {
    let control = new_control().await;
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_upstream = hits.clone();
    let (upstream_port, upstream_join) = spawn_http_server(move |_req| {
        hits_for_upstream.fetch_add(1, Ordering::SeqCst);
        Response::builder()
            .status(200)
            .header("content-type", "application/json")
            .body(http_body_util::Full::new(hyper::body::Bytes::from_static(
                br#"{"upstream":"ok"}"#,
            )))
            .unwrap()
    })
    .await;
    let svc = create_and_start_service(
        &control,
        "mar-script-svc",
        Some(UpstreamConfig::Fixed {
            url: format!("http://127.0.0.1:{}", upstream_port),
        }),
    )
    .await;
    let port = bound_port(&svc);
    let script = MockResponseSpec {
        kind: mockproxyrs_core::domain::ResponseKind::Script,
        status: 200,
        headers: Vec::new(),
        content_type: None,
        charset: None,
        body_encoding: BodyEncoding::Text,
        body: r#"return { status: 203, contentType: "application/json", body: JSON.stringify({ from: "script" }) };"#.into(),
    };
    let rule = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/mar-script".into()),
                method: Some("GET".into()),
                mode: Some("mock_and_record".into()),
                response: Some(script),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let r = send(port, "GET", "/mar-script", &[], None).await.unwrap();
    assert_eq!(r.status, 203);
    assert_eq!(r.json(), serde_json::json!({"from": "script"}));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let mut script_event = None;
    for _ in 0..40 {
        let page = control
            .query_events(EventQuery {
                filter: EventFilter {
                    rule_id: Some(rule.id.clone()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(e) = page.items.into_iter().next() {
            script_event = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let script_event = script_event.expect("script mock_and_record event");
    assert_eq!(script_event.response_status, Some(200));
    assert_eq!(
        script_event.response_body.as_deref(),
        Some(r#"{"upstream":"ok"}"#)
    );
    upstream_join.abort();

    // 上游不可达：客户端仍拿到 Mock，事件记录上游错误
    let bad_svc = create_and_start_service(
        &control,
        "mar-bad-upstream",
        Some(UpstreamConfig::Fixed {
            url: "http://127.0.0.1:1".into(),
        }),
    )
    .await;
    let bad_port = bound_port(&bad_svc);
    control
        .create_rule(
            &bad_svc.id,
            RuleFields {
                url_pattern: Some("/mar-fail".into()),
                method: Some("GET".into()),
                mode: Some("mock_and_record".into()),
                response: Some(static_response(200, r#"{"mock":"fallback"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let r = send(bad_port, "GET", "/mar-fail", &[], None).await.unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.json(), serde_json::json!({"mock": "fallback"}));
    let mut fail_event = None;
    for _ in 0..40 {
        let page = control
            .query_events(EventQuery {
                filter: EventFilter {
                    service_id: Some(bad_svc.id.clone()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(e) = page.items.into_iter().next() {
            fail_event = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let fail_event = fail_event.expect("failed upstream event");
    assert!(fail_event.is_recording);
    assert_eq!(
        fail_event.error_code.as_deref(),
        Some("UPSTREAM_UNREACHABLE")
    );
    assert!(fail_event.upstream_error.is_some());

    // 无上游：客户端仍拿到 Mock，事件记录 NO_ROUTE
    let no_up_svc = create_and_start_service(&control, "mar-no-upstream", None).await;
    let no_up_port = bound_port(&no_up_svc);
    control
        .create_rule(
            &no_up_svc.id,
            RuleFields {
                url_pattern: Some("/mar-no-up".into()),
                method: Some("GET".into()),
                mode: Some("mock_and_record".into()),
                response: Some(static_response(200, r#"{"mock":"no-upstream"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let r = send(no_up_port, "GET", "/mar-no-up", &[], None)
        .await
        .unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.json(), serde_json::json!({"mock": "no-upstream"}));
    let mut no_up_event = None;
    for _ in 0..40 {
        let page = control
            .query_events(EventQuery {
                filter: EventFilter {
                    service_id: Some(no_up_svc.id.clone()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(e) = page.items.into_iter().next() {
            no_up_event = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let no_up_event = no_up_event.expect("no upstream event");
    assert_eq!(no_up_event.error_code.as_deref(), Some("NO_ROUTE"));
    assert!(no_up_event.is_recording);
}

#[tokio::test]
async fn faults_and_upstream_errors() {
    let control = new_control().await;
    let svc = create_and_start_service(&control, "svc", None).await;
    let port = bound_port(&svc);

    // status_error
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/fault-status".into()),
                method: Some("GET".into()),
                fault: Some(Some(FaultConfig::StatusError {
                    status: 503,
                    headers: vec![],
                    content_type: Some("application/json".into()),
                    charset: None,
                    body: Some(r#"{"fault":true}"#.into()),
                })),
                response: Some(static_response(200, "{}")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let r = send(port, "GET", "/fault-status", &[], None).await.unwrap();
    assert_eq!(r.status, 503);
    assert_eq!(r.json()["fault"], serde_json::json!(true));

    // timeout：连接被断开，客户端报错
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/fault-timeout".into()),
                method: Some("GET".into()),
                fault: Some(Some(FaultConfig::Timeout { delay_ms: 50 })),
                response: Some(static_response(200, "{}")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let started = Instant::now();
    let r = send(port, "GET", "/fault-timeout", &[], None).await;
    assert!(r.is_err(), "timeout fault must close connection: {:?}", r);
    assert!(started.elapsed() < Duration::from_secs(2));

    // 上游不可达 → 502 UPSTREAM_UNREACHABLE
    let up_svc = create_and_start_service(
        &control,
        "up",
        Some(UpstreamConfig::Fixed {
            url: "http://127.0.0.1:1".into(),
        }),
    )
    .await;
    let r = send(bound_port(&up_svc), "GET", "/x", &[], None)
        .await
        .unwrap();
    assert_eq!(r.status, 502);
    assert_eq!(r.json()["error"], "UPSTREAM_UNREACHABLE");
    let page = control
        .query_events(EventQuery {
            filter: EventFilter {
                service_id: Some(up_svc.id.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        page.items[0].error_code.as_deref(),
        Some("UPSTREAM_UNREACHABLE")
    );
    assert_eq!(page.items[0].unmatched_reason.as_deref(), Some("NO_RULES"));
}
