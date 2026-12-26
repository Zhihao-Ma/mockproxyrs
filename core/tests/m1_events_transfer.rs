//! M1 事件/脱敏/导出/导入导出/乐观版本/持久化/脚本 crypto 验收测试

mod common;

use std::time::Duration;

use common::*;
use mockproxyrs_core::control::settings::SettingsPatch;
use mockproxyrs_core::control::types::{
    ExportScope, ImportConfigInput, ImportFormat, RuleFields, UpsertKeyRefInput, UpsertProfileInput,
};
use mockproxyrs_core::domain::{
    BodyEncoding, Charset, EventFilter, EventQuery, MockResponseSpec, RedactionSettings,
    ResponseKind, RuleMode,
};

async fn wait_for_event(
    control: &mockproxyrs_core::control::service::ControlService,
    filter: EventFilter,
) -> mockproxyrs_core::domain::RequestEvent {
    for _ in 0..60 {
        let page = control
            .query_events(EventQuery {
                filter: filter.clone(),
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(e) = page.items.into_iter().next() {
            return e;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("event not captured in time");
}

#[tokio::test]
async fn events_redaction_raw_mode_and_mcp_safe_projection() {
    let control = new_control().await;
    let view = create_and_start_service(&control, "login", None).await;
    let port = bound_port(&view);
    control
        .create_rule(
            &view.id,
            RuleFields {
                url_pattern: Some("/api/login".into()),
                method: Some("POST".into()),
                response: Some(static_response(200, r#"{"ok":true}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let r = send(
        port,
        "POST",
        "/api/login",
        &[
            ("Authorization", "Bearer secret-token"),
            ("Cookie", "sid=cookie-secret"),
        ],
        Some(br#"{"username":"alice","password":"p@ss","nested":{"token":"tok-1"}}"#),
    )
    .await
    .unwrap();
    assert_eq!(r.status, 200);

    let event = wait_for_event(
        &control,
        EventFilter {
            service_id: Some(view.id.clone()),
            ..Default::default()
        },
    )
    .await;
    assert!(event.redacted);
    let auth = event
        .request_headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("authorization"))
        .unwrap();
    assert_eq!(auth.value, "***");
    let cookie = event
        .request_headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("cookie"))
        .unwrap();
    assert_eq!(cookie.value, "***");
    let body = event.request_body.clone().unwrap();
    assert!(body.contains("\"password\":\"***\""), "body={}", body);
    assert!(body.contains("\"token\":\"***\""), "body={}", body);
    assert!(!body.contains("p@ss"));
    assert!(body.contains("alice"));

    // 开启 raw 模式（必须确认）
    let mut redaction = RedactionSettings {
        raw_mode: true,
        raw_mode_acknowledged: false,
        ..Default::default()
    };
    let err = control
        .update_settings(SettingsPatch {
            redaction: Some(redaction.clone()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "VALIDATION_FAILED");
    redaction.raw_mode_acknowledged = true;
    control
        .update_settings(SettingsPatch {
            redaction: Some(redaction),
            ..Default::default()
        })
        .await
        .unwrap();

    let r = send(
        port,
        "POST",
        "/api/login",
        &[("Authorization", "Bearer raw-secret-token")],
        Some(br#"{"password":"raw-password"}"#),
    )
    .await
    .unwrap();
    assert_eq!(r.status, 200);
    let mut raw_event = None;
    for _ in 0..60 {
        let page = control
            .query_events(EventQuery {
                filter: EventFilter {
                    service_id: Some(view.id.clone()),
                    ..Default::default()
                },
                limit: Some(10),
                ..Default::default()
            })
            .await
            .unwrap();
        if let Some(e) = page.items.into_iter().find(|e| !e.redacted) {
            raw_event = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let raw_event = raw_event.expect("raw event stored");
    assert!(
        raw_event
            .request_body
            .as_deref()
            .unwrap()
            .contains("raw-password")
    );
    // MCP 安全投影：永不返回 raw 明文
    let safe = control.mcp_safe_view(&raw_event);
    assert!(safe.redacted);
    assert!(safe.request_body.is_none());
    assert!(safe.request_body_omitted);
    let safe_auth = safe
        .request_headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("authorization"))
        .unwrap();
    assert_eq!(safe_auth.value, "***");
    // 导出同样安全投影
    let export = control
        .export_events(
            EventFilter {
                service_id: Some(view.id.clone()),
                ..Default::default()
            },
            Some(100),
            None,
        )
        .await
        .unwrap();
    assert!(export.count >= 2);
    assert!(export.items.iter().all(|e| e.redacted));
    assert!(
        export
            .items
            .iter()
            .all(|e| e.request_body.as_deref() != Some("{\"password\":\"raw-password\"}"))
    );

    // 未命中事件 mode=none → SQL mode IS NULL
    let r = send(port, "GET", "/nope", &[], None).await.unwrap();
    assert_eq!(r.status, 404);
    let missing = wait_for_event(
        &control,
        EventFilter {
            mode: Some("none".into()),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        missing.unmatched_reason.as_deref(),
        Some("PATH_NOT_MATCHED")
    );
    let count_none = control
        .count_events(EventFilter {
            mode: Some("none".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(count_none, 1);
    let count_all = control.count_events(EventFilter::default()).await.unwrap();
    assert_eq!(count_all, 3);
    let page = control.query_events(EventQuery::default()).await.unwrap();
    assert_eq!(page.total, 3);

    // 清空需要全部条件
    let cleared = control
        .clear_events(EventFilter {
            service_id: Some(view.id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(cleared, 3);
    assert_eq!(
        control.count_events(EventFilter::default()).await.unwrap(),
        0
    );
}

#[tokio::test]
async fn config_yaml_json_roundtrip_and_secret_scan() {
    let control = new_control().await;
    let input = mockproxyrs_core::control::types::CreateServiceInput {
        key: Some("bank-a-service".into()),
        name: "银行 A".into(),
        listen_addr: "127.0.0.1:18081".into(),
        upstream: Some(mockproxyrs_core::domain::UpstreamConfig::Fixed {
            url: "https://sandbox.example.com".into(),
        }),
        ..Default::default()
    };
    let svc = control.create_service(input).await.unwrap();
    let spec = MockResponseSpec {
        kind: ResponseKind::Static,
        status: 200,
        headers: vec![
            mockproxyrs_core::domain::HeaderEntry::new("X-Bank-Code", "0000"),
            mockproxyrs_core::domain::HeaderEntry::new("Set-Cookie", "a=1"),
            mockproxyrs_core::domain::HeaderEntry::new("Set-Cookie", "b=2"),
        ],
        content_type: Some("application/xml;charset=GBK".into()),
        charset: Some(Charset::Gbk),
        body_encoding: BodyEncoding::Text,
        body: "<xml>中文</xml>".into(),
    };
    let rule = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/api/balance".into()),
                method: Some("POST".into()),
                mode: Some("mock".into()),
                response: Some(spec.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    control
        .add_response_variant(mockproxyrs_core::control::types::AddVariantInput {
            rule_id: rule.id.clone(),
            name: "余额不足".into(),
            response: Some(static_response(200, r#"{"code":"1001"}"#)),
            kind: None,
            content: None,
            activate: false,
            expected_revision: None,
        })
        .await
        .unwrap();

    let exported = control
        .export_config(ExportScope::default(), ImportFormat::Yaml)
        .await
        .unwrap();
    assert!(
        exported.content.contains("schemaVersion: 1"),
        "{}",
        exported.content
    );
    assert!(exported.content.contains("bank-a-service"));
    assert!(exported.content.contains("balance"));
    // 敏感头 Set-Cookie 导出被脱敏并 warning
    assert!(exported.content.contains("***"));
    assert!(
        exported
            .warnings
            .iter()
            .any(|w| w.code == "SECRET_HEADER_REDACTED")
    );

    // 导入到空库里（dry-run → apply）
    let fresh = new_control().await;
    let dry = fresh
        .import_config(ImportConfigInput {
            format: ImportFormat::Yaml,
            content: exported.content.clone(),
            dry_run: true,
            prune: false,
        })
        .await
        .unwrap();
    assert!(dry.dry_run);
    assert!(dry.applied.is_none());
    assert!(
        dry.plan
            .actions
            .iter()
            .any(|a| a.entity == "service" && a.action == "create")
    );
    let applied = fresh
        .import_config(ImportConfigInput {
            format: ImportFormat::Yaml,
            content: exported.content.clone(),
            dry_run: false,
            prune: false,
        })
        .await
        .unwrap();
    assert!(applied.applied.is_some());
    let services = fresh.list_services().await.unwrap();
    assert_eq!(services.len(), 1);
    assert_eq!(services[0].key, "bank-a-service");
    let rules = fresh.list_rules(&services[0].id).await.unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].url_pattern, "/api/balance");
    assert_eq!(rules[0].response.charset, Some(Charset::Gbk));
    assert_eq!(rules[0].response.headers.len(), 3);
    assert_eq!(rules[0].response_variants.len(), 1);

    // JSON 导出也可导入
    let json_exported = control
        .export_config(ExportScope::default(), ImportFormat::Json)
        .await
        .unwrap();
    let fresh_json = new_control().await;
    fresh_json
        .import_config(ImportConfigInput {
            format: ImportFormat::Json,
            content: json_exported.content,
            dry_run: false,
            prune: false,
        })
        .await
        .unwrap();
    assert_eq!(fresh_json.list_services().await.unwrap().len(), 1);

    // secret 字段禁止
    let bad = r#"schemaVersion: 1
kind: mockproxyrs.config
nacosConnections:
  - key: c1
    name: c1
    serverAddr: http://127.0.0.1:8848/nacos
    password: plain-secret
"#;
    let err = control
        .import_config(ImportConfigInput {
            format: ImportFormat::Yaml,
            content: bad.into(),
            dry_run: true,
            prune: false,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "SECRET_FIELD_FORBIDDEN");

    // 不支持的 schemaVersion
    let err = control
        .import_config(ImportConfigInput {
            format: ImportFormat::Yaml,
            content: "schemaVersion: 2\nkind: mockproxyrs.config\n".into(),
            dry_run: true,
            prune: false,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "UNSUPPORTED_SCHEMA_VERSION");

    // 导出扫描：硬编码 Bearer token → SECRET_FIELD_FORBIDDEN
    let leaky = new_control().await;
    let svc = leaky
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "leaky".into(),
            listen_addr: "127.0.0.1:18090".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    leaky
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/leak".into()),
                response: Some(static_response(
                    200,
                    r#"{"auth":"Bearer abcdefghijklmnop"}"#,
                )),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let err = leaky
        .export_config(ExportScope::default(), ImportFormat::Yaml)
        .await
        .unwrap_err();
    assert_eq!(err.code, "SECRET_FIELD_FORBIDDEN");
}

#[tokio::test]
async fn revision_conflict_file_persistence_and_script_crypto() {
    let dir = temp_data_dir("persist");
    let control = new_file_control(dir.clone()).await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            name: "persist".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let before = svc.revision;
    let err = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/x".into()),
                expected_revision: Some(before + 99),
                response: Some(static_response(200, "{}")),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "REVISION_CONFLICT");
    let details = err.details.unwrap();
    assert_eq!(details["currentRevision"].as_u64(), Some(before));

    // 创建成功 revision 递增
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/x".into()),
                expected_revision: Some(before),
                response: Some(static_response(200, "{\"v\":1}")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let after = control.get_service(&svc.id).await.unwrap().revision;
    assert!(after > before);
    control.shutdown().await;
    drop(control);

    // 重开文件库：数据持久
    let reopened = new_file_control(dir).await;
    let services = reopened.list_services().await.unwrap();
    assert_eq!(services.len(), 1);
    let rules = reopened.list_rules(&services[0].id).await.unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].url_pattern, "/x");

    // 脚本 crypto + GBK 响应
    let profile = reopened
        .upsert_profile(UpsertProfileInput {
            id: None,
            key: "bank-a".into(),
            name: "银行 A".into(),
            description: None,
            default_charset: Some(Charset::Gbk),
            callbacks: None,
            expected_revision: None,
        })
        .await
        .unwrap();
    reopened
        .upsert_key_ref(UpsertKeyRefInput {
            id: None,
            profile_id: profile.id.clone(),
            name: "sign-key".into(),
            key_type: "raw_secret".into(),
            algorithm_hint: Some("HMAC-SHA256".into()),
            material: Some(mockproxyrs_core::control::types::KeyMaterialInput {
                format: "raw_utf8".into(),
                value: "test-secret-key".into(),
                password: None,
            }),
            replace: false,
        })
        .await
        .unwrap();
    let script_rule = reopened
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            key: Some("script-svc".into()),
            name: "script".into(),
            listen_addr: "127.0.0.1:0".into(),
            profile_id: Some(profile.id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    let starting = reopened.start_service(&script_rule.id).await.unwrap();
    let port = bound_port(&starting);
    reopened
        .create_rule(
            &script_rule.id,
            RuleFields {
                url_pattern: Some("/sign".into()),
                method: Some("POST".into()),
                response: Some(MockResponseSpec {
                    kind: ResponseKind::Script,
                    status: 200,
                    headers: vec![],
                    content_type: Some("text/plain".into()),
                    charset: Some(Charset::Gbk),
                    body_encoding: BodyEncoding::Text,
                    body: r#"
                        const sig = crypto.hmac({ algorithm: "HMAC-SHA256", keyRef: "sign-key", data: request.body, dataEncoding: "utf8", outputEncoding: "hex" });
                        return { status: 200, contentType: "text/plain", charset: "gbk", body: "中文:" + sig };
                    "#
                    .into(),
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let r = send(port, "POST", "/sign", &[], Some(b"hello"))
        .await
        .unwrap();
    assert_eq!(r.status, 200);
    let expected_sig = hex::encode(
        mockproxyrs_core::mock::crypto::hmac_sha256(b"test-secret-key", b"hello").unwrap(),
    );
    let text = mockproxyrs_core::mock::crypto::decode_charset(&r.body, "gbk").unwrap();
    assert_eq!(text, format!("中文:{}", expected_sig));
    assert!(
        r.header("content-type")
            .unwrap()
            .to_lowercase()
            .contains("charset=gbk")
    );

    // 不存在的 keyRef → 500 KEY_REF_NOT_FOUND 且事件 error_code 一致
    reopened
        .create_rule(
            &script_rule.id,
            RuleFields {
                url_pattern: Some("/sign-bad".into()),
                method: Some("POST".into()),
                response: Some(MockResponseSpec {
                    kind: ResponseKind::Script,
                    body: r#"return { status: 200, body: crypto.hmac({ keyRef: "no-such-key", data: "x" }) };"#.into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let r = send(port, "POST", "/sign-bad", &[], Some(b"x"))
        .await
        .unwrap();
    assert_eq!(r.status, 500);
    assert_eq!(r.json()["error"], "KEY_REF_NOT_FOUND");
    reopened.shutdown().await;
}

#[tokio::test]
async fn config_roundtrip_preserves_mock_and_record_mode() {
    let control = new_control().await;
    let svc = control
        .create_service(mockproxyrs_core::control::types::CreateServiceInput {
            key: Some("mar-config-svc".into()),
            name: "mar-config".into(),
            listen_addr: "127.0.0.1:0".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/api/mar".into()),
                method: Some("GET".into()),
                mode: Some("mock_and_record".into()),
                response: Some(static_response(200, r#"{"mock":true}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let exported = control
        .export_config(ExportScope::default(), ImportFormat::Yaml)
        .await
        .unwrap();
    assert!(
        exported.content.contains("mode: mock_and_record"),
        "{}",
        exported.content
    );

    let fresh = new_control().await;
    fresh
        .import_config(ImportConfigInput {
            format: ImportFormat::Yaml,
            content: exported.content,
            dry_run: false,
            prune: false,
        })
        .await
        .unwrap();
    let services = fresh.list_services().await.unwrap();
    assert_eq!(services.len(), 1);
    let rules = fresh.list_rules(&services[0].id).await.unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].mode, RuleMode::MockAndRecord);
}
