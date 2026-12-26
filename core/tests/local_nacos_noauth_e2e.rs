//! AC-08 补充：本机/回环 Nacos 2.3.0 **未开启鉴权**模式自动化验证
//!
//! 需要先在本机启动 Nacos 2.3.0（auth disabled），默认 `http://127.0.0.1:8848/nacos`，
//! 可用 `LOCAL_NACOS_ADDR` 覆盖。默认 `#[ignore]`，与 `scripts/nas/verify-nacos.sh --local` 配套。

mod common;

use std::time::Duration;

use common::*;
use hyper::Method;
use hyper::header::HeaderMap;
use mockproxyrs_core::control::types::{
    CreateServiceInput, RuleFields, UpsertNacosConnectionInput,
};
use mockproxyrs_core::domain::{
    EventFilter, EventQuery, NacosAuthMode, NacosEnvironment, NacosRegisterConfig,
    NacosRegistrationState, UpstreamConfig,
};

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

async fn http_form(
    client: &mockproxyrs_core::proxy::UpstreamClient,
    method: Method,
    url: &str,
    body: Option<String>,
) -> Result<(u16, String), String> {
    let mut headers = HeaderMap::new();
    headers.insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    let resp = client
        .simple_request(
            method,
            url,
            headers,
            body.map(hyper::body::Bytes::from),
            true,
            5000,
            5000,
            1024 * 1024,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok((
        resp.status,
        String::from_utf8_lossy(&resp.body).into_owned(),
    ))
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
#[ignore = "requires local Nacos 2.3.0 without auth (see docs/guides/nacos-local.md)"]
async fn local_nacos_noauth_register_discover_deregister() {
    let addr = env_or("LOCAL_NACOS_ADDR", "http://127.0.0.1:8848/nacos");
    let client = mockproxyrs_core::proxy::UpstreamClient::new();

    // 创建个人 namespace（未开鉴权时无需 token；已存在也视为成功）
    let ns = format!("mock-m1-local-{}", uuid::Uuid::new_v4().simple());
    let form = format!(
        "customNamespaceId={0}&namespaceName={0}&namespaceDesc=local+noauth+test",
        ns
    );
    let (status, text) = http_form(
        &client,
        Method::POST,
        &format!("{}/v1/console/namespaces", addr),
        Some(form),
    )
    .await
    .unwrap();
    assert!(
        (200..300).contains(&status) || text.contains("already exist"),
        "create namespace failed: {} {}",
        status,
        text
    );

    let control = new_control().await;
    let conn = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "local-noauth".into(),
            name: "local noauth".into(),
            server_addr: addr.clone(),
            namespace: Some(ns.clone()),
            group_name: Some("MOCK_PERSONAL".into()),
            environment: Some(NacosEnvironment::Dev),
            auth_mode: Some(NacosAuthMode::None),
            username: None,
            password: None,
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: Some(2000),
        })
        .await
        .unwrap();
    let test = control.test_nacos_connection(&conn.id).await.unwrap();
    assert!(test.ok, "connection test failed: {:?}", test);

    let svc = control
        .create_service(CreateServiceInput {
            key: Some("noauth-b-mock".into()),
            name: "noauth-b-mock".into(),
            listen_addr: "127.0.0.1:0".into(),
            nacos_register: Some(NacosRegisterConfig {
                enabled: true,
                connection_id: conn.id.clone(),
                service_name: "b-service".into(),
                namespace: None,
                group: None,
                advertise_ip: "127.0.0.1".into(),
                metadata: Default::default(),
                allow_shared_target: false,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let started = control.start_service(&svc.id).await.unwrap();
    let port = bound_port(&started);
    control
        .create_rule(
            &svc.id,
            RuleFields {
                url_pattern: Some("/hello".into()),
                method: Some("GET".into()),
                mode: Some("mock".into()),
                response: Some(static_response(200, r#"{"source":"mock-b-noauth"}"#)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    wait_reg(
        &control,
        &svc.id,
        |r| matches!(r, NacosRegistrationState::Registered { .. }),
        Duration::from_secs(10),
    )
    .await;

    // 未鉴权 OpenAPI 直接可看到实例（metadata mockproxy=true）
    let (status, text) = http_form(
        &client,
        Method::GET,
        &format!(
            "{}/v1/ns/instance/list?serviceName=MOCK_PERSONAL%40%40b-service&namespaceId={}&healthyOnly=true",
            addr, ns
        ),
        None,
    )
    .await
    .unwrap();
    assert_eq!(status, 200, "instance list: {}", text);
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let hosts = json["hosts"].as_array().cloned().unwrap_or_default();
    assert!(
        hosts.iter().any(|h| h["port"].as_u64() == Some(port as u64)
            && h["metadata"]["mockproxy"] == serde_json::json!("true")),
        "registered instance missing in Nacos: {}",
        text
    );

    // 上游发现指向同一 namespace/group：只有 mockproxy 自己 → 排除后 503，不自循环
    let self_svc = control
        .create_service(CreateServiceInput {
            key: Some("noauth-self-check".into()),
            name: "noauth-self-check".into(),
            listen_addr: "127.0.0.1:0".into(),
            upstream: Some(UpstreamConfig::Nacos {
                connection_id: conn.id.clone(),
                service_name: "b-service".into(),
                namespace: Some(ns.clone()),
                group: Some("MOCK_PERSONAL".into()),
                healthy_only: true,
                cache_ttl_ms: 500,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let self_started = control.start_service(&self_svc.id).await.unwrap();
    let r = send(bound_port(&self_started), "GET", "/hello", &[], None)
        .await
        .unwrap();
    assert_eq!(r.status, 503);
    assert_eq!(r.json()["error"], "NACOS_NO_UPSTREAM_INSTANCE");
    let page = control
        .query_events(EventQuery {
            filter: EventFilter {
                service_id: Some(self_svc.id.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        page.items
            .iter()
            .any(|e| e.error_code.as_deref() == Some("NACOS_NO_UPSTREAM_INSTANCE"))
    );

    // 停止 → 注销；Nacos API 不再返回实例
    let stopped = control.stop_service(&svc.id).await.unwrap();
    assert!(!stopped.running);
    wait_reg(
        &control,
        &svc.id,
        |r| matches!(r, NacosRegistrationState::Disabled),
        Duration::from_secs(5),
    )
    .await;
    let mut gone = false;
    for _ in 0..20 {
        let (status, text) = http_form(
            &client,
            Method::GET,
            &format!(
                "{}/v1/ns/instance/list?serviceName=MOCK_PERSONAL%40%40b-service&namespaceId={}&healthyOnly=true",
                addr, ns
            ),
            None,
        )
        .await
        .unwrap();
        if status == 200 {
            let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            let hosts = json["hosts"].as_array().cloned().unwrap_or_default();
            if !hosts
                .iter()
                .any(|h| h["port"].as_u64() == Some(port as u64))
            {
                gone = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(gone, "instance still present after deregister");
    control.shutdown().await;
}
