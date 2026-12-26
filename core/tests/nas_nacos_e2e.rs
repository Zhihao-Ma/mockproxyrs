//! AC-08 / NAC-08 真实 NAS Nacos 2.3.0（鉴权开启）端到端验证
//!
//! 默认 `#[ignore]`，需显式提供环境变量运行：
//! NAS_NACOS_ADDR / NAS_NACOS_USER / NAS_NACOS_PASSWORD / NAS_DEMO_A_URL /
//! MOCKPROXY_ADVERTISE_IP / MOCKPROXY_VERIFY_PORT。

mod common;

use std::time::Duration;

use common::*;
use hyper::header::{HeaderMap, HeaderValue};
use mockproxyrs_core::control::types::{
    CreateServiceInput, NacosStatusResponse, RuleFields, UpsertNacosConnectionInput,
};
use mockproxyrs_core::domain::{
    EventFilter, EventQuery, NacosAuthMode, NacosEnvironment, NacosRegisterConfig,
    NacosRegistrationState, UpstreamConfig,
};

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

async fn http_get_json(url: &str) -> Result<(u16, serde_json::Value), String> {
    let client = mockproxyrs_core::proxy::UpstreamClient::new();
    let resp = client
        .simple_request(
            hyper::Method::GET,
            url,
            HeaderMap::<HeaderValue>::new(),
            None,
            true,
            5000,
            10000,
            4 * 1024 * 1024,
        )
        .await
        .map_err(|e| e.to_string())?;
    let value =
        serde_json::from_slice::<serde_json::Value>(&resp.body).unwrap_or(serde_json::Value::Null);
    Ok((resp.status, value))
}

async fn wait_reg(
    control: &mockproxyrs_core::control::service::ControlService,
    service_id: &str,
    pred: impl Fn(&NacosRegistrationState) -> bool,
    timeout: Duration,
) -> NacosRegistrationState {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let view = control.get_service(service_id).await.unwrap();
        if let Some(reg) = &view.nacos_registration
            && pred(reg)
        {
            return reg.clone();
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("registration timeout, last={:?}", view.nacos_registration);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test]
#[ignore = "requires NAS Nacos 2.3.0 + Spring Boot demo A/B (see docs/guides/nacos-local.md)"]
async fn nas_nacos_auth_enabled_register_mock_record_and_deregister() {
    let nacos_addr = env_or("NAS_NACOS_ADDR", "http://192.168.5.8:8848/nacos");
    let user = env_or("NAS_NACOS_USER", "nacos");
    let password = std::env::var("NAS_NACOS_PASSWORD").expect("NAS_NACOS_PASSWORD required");
    let demo_a = env_or("NAS_DEMO_A_URL", "http://192.168.5.8:8080");
    let advertise_ip = env_or("MOCKPROXY_ADVERTISE_IP", "192.168.5.128");
    let port: u16 = env_or("MOCKPROXY_VERIFY_PORT", "18081").parse().unwrap();

    let control = new_control().await;
    let personal = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "nas-personal".into(),
            name: "NAS personal".into(),
            server_addr: nacos_addr.clone(),
            namespace: Some("mock-personal".into()),
            group_name: Some("MOCK_PERSONAL".into()),
            environment: Some(NacosEnvironment::Dev),
            auth_mode: Some(NacosAuthMode::UsernamePassword),
            username: Some(user.clone()),
            password: Some(password.clone()),
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: Some(3000),
        })
        .await
        .unwrap();
    let real = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "nas-real".into(),
            name: "NAS real".into(),
            server_addr: nacos_addr.clone(),
            namespace: Some("dev-real".into()),
            group_name: Some("DEFAULT_GROUP".into()),
            environment: Some(NacosEnvironment::Dev),
            auth_mode: Some(NacosAuthMode::UsernamePassword),
            username: Some(user),
            password: Some(password),
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: Some(3000),
        })
        .await
        .unwrap();

    let test = control.test_nacos_connection(&personal.id).await.unwrap();
    assert!(test.ok, "nacos connection test failed: {:?}", test);

    let svc = control
        .create_service(CreateServiceInput {
            key: Some("nas-b-mock".into()),
            name: "b-service-mock".into(),
            listen_addr: format!("0.0.0.0:{}", port),
            upstream: Some(UpstreamConfig::Nacos {
                connection_id: real.id.clone(),
                service_name: "b-service".into(),
                namespace: Some("dev-real".into()),
                group: Some("DEFAULT_GROUP".into()),
                healthy_only: true,
                cache_ttl_ms: 1000,
            }),
            nacos_register: Some(NacosRegisterConfig {
                enabled: true,
                connection_id: personal.id.clone(),
                service_name: "b-service".into(),
                namespace: None,
                group: None,
                advertise_ip: advertise_ip.clone(),
                metadata: Default::default(),
                allow_shared_target: false,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let mocked_body = r#"{"source":"mock-b","service":"b-service","mockproxy":true}"#;
    let rule = control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/hello".into()),
                method: Some("GET".into()),
                mode: Some("mock".into()),
                response: Some(static_response(200, mocked_body)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let started = control.start_service(&svc.id).await.unwrap();
    assert_eq!(
        started.bound_addr.as_deref(),
        Some(format!("0.0.0.0:{}", port).as_str())
    );
    wait_reg(
        &control,
        &svc.id,
        |r| matches!(r, NacosRegistrationState::Registered { .. }),
        Duration::from_secs(15),
    )
    .await;
    println!(
        "[nas-e2e] registered in nacos as b-service@{}",
        advertise_ip
    );

    // A 的 LoadBalancer 缓存 TTL 5s：轮询等待命中 mock
    let mut saw_mock = false;
    let mut last = serde_json::Value::Null;
    for _ in 0..20 {
        let (status, body) = http_get_json(&format!("{}/call-b", demo_a)).await.unwrap();
        last = serde_json::json!({"status": status, "body": body});
        if status == 200
            && body["ok"] == serde_json::json!(true)
            && body["b"]["source"] == serde_json::json!("mock-b")
        {
            saw_mock = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(saw_mock, "A did not hit mockproxy: last={}", last);
    println!("[nas-e2e] A Feign -> mockproxy mock response OK: {}", last);

    // 录制模式：经 Nacos 上游发现真实 B（dev-real），排除 mockproxy 实例
    control
        .set_rule_mode(&rule.id, "record", None)
        .await
        .unwrap();
    let mut recorded = serde_json::Value::Null;
    for _ in 0..20 {
        let (status, body) = http_get_json(&format!("{}/call-b", demo_a)).await.unwrap();
        recorded = serde_json::json!({"status": status, "body": body});
        if status == 200
            && body["ok"] == serde_json::json!(true)
            && body["b"]["source"] == serde_json::json!("real-b")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(
        recorded["body"]["b"]["source"], "real-b",
        "record must forward to real B: {}",
        recorded
    );
    println!("[nas-e2e] record mode forwarded to real B OK: {}", recorded);

    // 事件：录制事件包含上游地址 = 真实 B 实例
    let mut event = None;
    for _ in 0..40 {
        let page = control
            .query_events(EventQuery {
                filter: EventFilter {
                    service_id: Some(svc.id.clone()),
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
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let event = event.expect("record event");
    assert!(event.is_recording);
    let upstream_addr = event.upstream_address.clone().unwrap_or_default();
    assert!(
        upstream_addr.starts_with("192.168.5.8:"),
        "upstream={}",
        upstream_addr
    );
    assert!(
        event
            .response_body
            .as_deref()
            .unwrap_or("")
            .contains("real-b")
    );
    assert!(
        !event
            .response_body
            .as_deref()
            .unwrap_or("")
            .contains("mock-b")
    );

    // 自循环/无真实实例护栏：上游指向 personal namespace（只有 mockproxy 自己）→ 503
    let self_svc = control
        .create_service(CreateServiceInput {
            key: Some("self-loop-check".into()),
            name: "self-loop-check".into(),
            listen_addr: "127.0.0.1:0".into(),
            upstream: Some(UpstreamConfig::Nacos {
                connection_id: personal.id.clone(),
                service_name: "b-service".into(),
                namespace: Some("mock-personal".into()),
                group: Some("MOCK_PERSONAL".into()),
                healthy_only: true,
                cache_ttl_ms: 500,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let self_started = control.start_service(&self_svc.id).await.unwrap();
    let self_port = bound_port(&self_started);
    let r = send(self_port, "GET", "/hello", &[], None).await.unwrap();
    assert_eq!(r.status, 503);
    assert_eq!(r.json()["error"], "NACOS_NO_UPSTREAM_INSTANCE");
    println!("[nas-e2e] self/mock instances excluded from discovery OK");

    // 状态查询接口 + 停止注销
    let status: NacosStatusResponse = control
        .get_nacos_status(Some(svc.id.clone()))
        .await
        .unwrap();
    assert!(!status.registrations.is_empty());
    let stopped = control.stop_service(&svc.id).await.unwrap();
    assert!(!stopped.running);
    wait_reg(
        &control,
        &svc.id,
        |r| matches!(r, NacosRegistrationState::Disabled),
        Duration::from_secs(5),
    )
    .await;
    println!("[nas-e2e] deregistered on stop OK");

    // A 再次调用应回到 503 无实例（允许 LB 缓存延迟）
    let mut back_to_503 = false;
    for _ in 0..20 {
        let (status, body) = http_get_json(&format!("{}/call-b", demo_a)).await.unwrap();
        if status == 503 && body["ok"] == serde_json::json!(false) {
            back_to_503 = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        back_to_503,
        "A should fall back to 503 after mockproxy stops"
    );
    println!("[nas-e2e] A falls back to 503 after deregister OK");

    control.shutdown().await;
}
