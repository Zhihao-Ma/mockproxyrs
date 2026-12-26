//! M1 Nacos 接入（本地桩 Nacos 服务器）与 MCP 工具端到端验收测试

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

use mockproxyrs_core::control::types::{CreateServiceInput, UpsertNacosConnectionInput};
use mockproxyrs_core::domain::{
    NacosAuthMode, NacosEnvironment, NacosRegisterConfig, NacosRegistrationState, UpstreamConfig,
};

#[derive(Debug, Clone)]
struct Rec {
    method: String,
    path: String,
    query: String,
    body: String,
}

#[derive(Default)]
struct NacosState {
    requests: Vec<Rec>,
    hosts: Vec<serde_json::Value>,
    reject_token_once: bool,
    login_count: usize,
}

struct FakeNacos {
    port: u16,
    state: Arc<Mutex<NacosState>>,
    join: tokio::task::JoinHandle<()>,
}

impl FakeNacos {
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/nacos", self.port)
    }
    fn requests(&self) -> Vec<Rec> {
        self.state.lock().unwrap().requests.clone()
    }
    fn set_hosts(&self, hosts: Vec<serde_json::Value>) {
        self.state.lock().unwrap().hosts = hosts;
    }
    fn clear_requests(&self) {
        self.state.lock().unwrap().requests.clear();
    }
}

async fn spawn_fake_nacos() -> FakeNacos {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(NacosState::default()));
    let state_clone = state.clone();
    let join = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let state = state_clone.clone();
            tokio::spawn(async move {
                let io = TokioIo::new(stream);
                let service = service_fn(move |req| {
                    let state = state.clone();
                    async move { Ok::<_, std::convert::Infallible>(handle_nacos(req, state).await) }
                });
                let _ = http1::Builder::new().serve_connection(io, service).await;
            });
        }
    });
    FakeNacos { port, state, join }
}

async fn handle_nacos(
    req: Request<Incoming>,
    state: Arc<Mutex<NacosState>>,
) -> Response<Full<Bytes>> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let (_parts, body) = req.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    state.lock().unwrap().requests.push(Rec {
        method: method.to_string(),
        path: path.clone(),
        query: query.clone(),
        body: text.clone(),
    });
    let json = |status: StatusCode, value: serde_json::Value| {
        Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(value.to_string())))
            .unwrap()
    };
    let text_resp = |status: StatusCode, body: &str| {
        Response::builder()
            .status(status)
            .body(Full::new(Bytes::from(body.to_string())))
            .unwrap()
    };
    match (method.as_str(), path.as_str()) {
        ("POST", "/nacos/v1/auth/login") => {
            state.lock().unwrap().login_count += 1;
            if text.contains("username=nacos") && text.contains("password=") {
                json(
                    StatusCode::OK,
                    serde_json::json!({"accessToken":"tok-123","tokenTtl":18000,"globalAdmin":true}),
                )
            } else {
                text_resp(StatusCode::FORBIDDEN, "unknown user!")
            }
        }
        ("POST", "/nacos/v1/ns/instance") => text_resp(StatusCode::OK, "ok"),
        ("DELETE", "/nacos/v1/ns/instance") => text_resp(StatusCode::OK, "ok"),
        ("PUT", "/nacos/v1/ns/instance/beat") => json(
            StatusCode::OK,
            serde_json::json!({"clientBeatInterval":3000,"code":10200}),
        ),
        ("GET", "/nacos/v1/ns/instance/list") => {
            let mut st = state.lock().unwrap();
            if st.reject_token_once {
                st.reject_token_once = false;
                return text_resp(StatusCode::FORBIDDEN, "token expired!");
            }
            let hosts = st.hosts.clone();
            json(
                StatusCode::OK,
                serde_json::json!({"name":"demo","hosts":hosts,"cacheMillis":10000}),
            )
        }
        ("GET", "/nacos/v1/ns/operator/metrics") => {
            json(StatusCode::OK, serde_json::json!({"status":"UP"}))
        }
        _ => text_resp(StatusCode::NOT_FOUND, "not found"),
    }
}

async fn wait_registration(
    control: &mockproxyrs_core::control::service::ControlService,
    service_id: &str,
    predicate: impl Fn(&NacosRegistrationState) -> bool,
    timeout: Duration,
) -> NacosRegistrationState {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let view = control.get_service(service_id).await.unwrap();
        if let Some(reg) = &view.nacos_registration
            && predicate(reg)
        {
            return reg.clone();
        }
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "registration did not reach expected state, last={:?}",
                view.nacos_registration
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn nacos_guardrails_and_validation() {
    let control = new_control().await;
    let prod = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "prod-nacos".into(),
            name: "prod".into(),
            server_addr: "http://127.0.0.1:8848/nacos".into(),
            namespace: Some("mock-personal".into()),
            group_name: Some("MOCK_PERSONAL".into()),
            environment: Some(NacosEnvironment::Prod),
            auth_mode: Some(NacosAuthMode::None),
            username: None,
            password: None,
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: None,
        })
        .await
        .unwrap();
    let unknown = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "unknown-nacos".into(),
            name: "unknown".into(),
            server_addr: "http://127.0.0.1:8848".into(),
            namespace: Some("mock-personal".into()),
            group_name: Some("MOCK_PERSONAL".into()),
            environment: Some(NacosEnvironment::Unknown),
            auth_mode: Some(NacosAuthMode::None),
            username: None,
            password: None,
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: None,
        })
        .await
        .unwrap();
    let dev = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "dev-nacos".into(),
            name: "dev".into(),
            server_addr: "http://127.0.0.1:8848".into(),
            namespace: Some("public".into()),
            group_name: Some("DEFAULT_GROUP".into()),
            environment: Some(NacosEnvironment::Dev),
            auth_mode: Some(NacosAuthMode::None),
            username: None,
            password: None,
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: None,
        })
        .await
        .unwrap();

    let register = |conn: &str, allow_shared: bool| NacosRegisterConfig {
        enabled: true,
        connection_id: conn.to_string(),
        service_name: "b-service".into(),
        namespace: None,
        group: None,
        advertise_ip: "127.0.0.1".into(),
        metadata: Default::default(),
        allow_shared_target: allow_shared,
    };

    // prod 硬阻断（即使 allow_shared_target=true）
    let err = control
        .create_service(CreateServiceInput {
            name: "s-prod".into(),
            listen_addr: "127.0.0.1:0".into(),
            nacos_register: Some(register(&prod.id, true)),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "NACOS_PRODUCTION_BLOCKED");

    // unknown 阻断
    let err = control
        .create_service(CreateServiceInput {
            name: "s-unknown".into(),
            listen_addr: "127.0.0.1:0".into(),
            nacos_register: Some(register(&unknown.id, true)),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "NACOS_ENVIRONMENT_UNVERIFIED");

    // 共享默认目标需确认
    let err = control
        .create_service(CreateServiceInput {
            name: "s-dev".into(),
            listen_addr: "127.0.0.1:0".into(),
            nacos_register: Some(register(&dev.id, false)),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "NACOS_SHARED_TARGET_CONFIRMATION_REQUIRED");

    // 确认后创建成功，但重复目标被拒
    let svc1 = control
        .create_service(CreateServiceInput {
            name: "s-dev".into(),
            listen_addr: "127.0.0.1:0".into(),
            nacos_register: Some(register(&dev.id, true)),
            ..Default::default()
        })
        .await
        .unwrap();
    let err = control
        .create_service(CreateServiceInput {
            name: "s-dev-2".into(),
            listen_addr: "127.0.0.1:0".into(),
            nacos_register: Some(register(&dev.id, true)),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "NACOS_SERVICE_NAME_CONFLICT");
    let _ = svc1;

    // serverAddr 含 userinfo 被拒
    let err = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "bad".into(),
            name: "bad".into(),
            server_addr: "http://user:pass@127.0.0.1:8848".into(),
            namespace: None,
            group_name: None,
            environment: Some(NacosEnvironment::Dev),
            auth_mode: Some(NacosAuthMode::None),
            username: None,
            password: None,
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "VALIDATION_FAILED");

    // auth_mode=none 不接受凭证字段
    let err = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "bad2".into(),
            name: "bad2".into(),
            server_addr: "http://127.0.0.1:8848".into(),
            namespace: None,
            group_name: None,
            environment: Some(NacosEnvironment::Dev),
            auth_mode: Some(NacosAuthMode::None),
            username: Some("nacos".into()),
            password: None,
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "VALIDATION_FAILED");
}

#[tokio::test]
async fn nacos_register_heartbeat_deregister_with_auth() {
    let fake = spawn_fake_nacos().await;
    let control = new_control().await;
    let conn = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "personal".into(),
            name: "personal".into(),
            server_addr: fake.url(),
            namespace: Some("mock-personal".into()),
            group_name: Some("MOCK_PERSONAL".into()),
            environment: Some(NacosEnvironment::Dev),
            auth_mode: Some(NacosAuthMode::UsernamePassword),
            username: Some("nacos".into()),
            password: Some("nacos-pass".into()),
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: Some(2000),
        })
        .await
        .unwrap();
    assert!(conn.has_password);
    let view_json = serde_json::to_string(&conn).unwrap();
    assert!(
        !view_json.contains("nacos-pass"),
        "connection view must not echo secrets"
    );

    let svc = control
        .create_service(CreateServiceInput {
            key: Some("b-mock".into()),
            name: "b-mock".into(),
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
    wait_registration(
        &control,
        &svc.id,
        |r| matches!(r, NacosRegistrationState::Registered { .. }),
        Duration::from_secs(5),
    )
    .await;

    let reqs = fake.requests();
    let login = reqs
        .iter()
        .find(|r| r.path == "/nacos/v1/auth/login")
        .expect("login called");
    assert!(login.body.contains("username=nacos"));
    let register = reqs
        .iter()
        .find(|r| r.method == "POST" && r.path == "/nacos/v1/ns/instance")
        .expect("register called");
    assert!(
        register.query.contains("accessToken=tok-123"),
        "query={}",
        register.query
    );
    assert!(
        register
            .body
            .contains("serviceName=MOCK_PERSONAL%40%40b-service"),
        "body={}",
        register.body
    );
    assert!(
        !register.body.contains("groupName="),
        "groupName must be omitted: {}",
        register.body
    );
    assert!(register.body.contains("ephemeral=true"));
    assert!(register.body.contains(&format!("port={}", port)));
    assert!(register.body.contains("ip=127.0.0.1"));
    assert!(register.body.to_lowercase().contains("mockproxy"));
    // 非 public namespace 需携带 namespaceId
    assert!(
        register.body.contains("namespaceId=mock-personal"),
        "body={}",
        register.body
    );

    // 至少一次心跳（周期 5s，注册后开始计）
    let mut beat_seen = false;
    for _ in 0..70 {
        if fake
            .requests()
            .iter()
            .any(|r| r.method == "PUT" && r.path == "/nacos/v1/ns/instance/beat")
        {
            beat_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(beat_seen, "heartbeat must be sent");
    let beat = fake
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT" && r.path == "/nacos/v1/ns/instance/beat")
        .unwrap();
    assert!(
        beat.query.contains("beat="),
        "beat query must contain beat json: {}",
        beat.query
    );
    assert!(
        beat.query
            .contains("serviceName=MOCK_PERSONAL%40%40b-service"),
        "beat query must use grouped serviceName: {}",
        beat.query
    );
    assert!(
        !beat.query.contains("groupName="),
        "beat must omit groupName: {}",
        beat.query
    );

    // 停止 → 注销（DELETE）
    fake.clear_requests();
    let stopped = control.stop_service(&svc.id).await.unwrap();
    assert!(!stopped.running);
    assert!(
        fake.requests()
            .iter()
            .any(|r| r.method == "DELETE" && r.path == "/nacos/v1/ns/instance"),
        "deregister must be called on stop"
    );
    fake.join.abort();
    control.shutdown().await;
}

#[tokio::test]
async fn nacos_discovery_excludes_mockproxy_and_self_and_empty_returns_503() {
    let fake = spawn_fake_nacos().await;
    let control = new_control().await;
    let (up_port, up_join) =
        spawn_http_server(|_req| text_response(200, "application/json", r#"{"from":"upstream"}"#))
            .await;
    let conn = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "real".into(),
            name: "real".into(),
            server_addr: fake.url(),
            namespace: Some("dev-real".into()),
            group_name: Some("DEFAULT_GROUP".into()),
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
    let svc = control
        .create_service(CreateServiceInput {
            key: Some("order".into()),
            name: "order".into(),
            listen_addr: "127.0.0.1:0".into(),
            upstream: Some(UpstreamConfig::Nacos {
                connection_id: conn.id.clone(),
                service_name: "b-service".into(),
                namespace: Some("dev-real".into()),
                group: Some("DEFAULT_GROUP".into()),
                healthy_only: true,
                cache_ttl_ms: 5000,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let started = control.start_service(&svc.id).await.unwrap();
    let port = bound_port(&started);

    // 仅存在 mockproxy 实例 → 立即 503，不转发给自己/其他 mock
    fake.set_hosts(vec![serde_json::json!({
        "ip": "127.0.0.1", "port": up_port, "weight": 1.0, "healthy": true, "enabled": true,
        "metadata": {"mockproxy": "true"}
    })]);
    let r = send(port, "GET", "/api", &[], None).await.unwrap();
    assert_eq!(r.status, 503);
    assert_eq!(r.json()["error"], "NACOS_NO_UPSTREAM_INSTANCE");

    // 真实实例 + 不健康 + mockproxy → 选中真实实例
    fake.set_hosts(vec![
        serde_json::json!({"ip": "127.0.0.1", "port": up_port, "weight": 1.0, "healthy": true, "enabled": true, "metadata": {}}),
        serde_json::json!({"ip": "127.0.0.1", "port": 1, "weight": 1.0, "healthy": false, "enabled": true, "metadata": {}}),
        serde_json::json!({"ip": "127.0.0.1", "port": 2, "weight": 1.0, "healthy": true, "enabled": true, "metadata": {"mockproxy": "true"}}),
    ]);
    // 缓存 TTL 5s，换 hosts 前清空缓存靠等待；先等 ttl 过期
    tokio::time::sleep(Duration::from_millis(150)).await;
    // 缓存可能非空（之前被清空为空列表），空缓存会重查
    let r = send(port, "GET", "/api", &[], None).await.unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["from"], "upstream");

    // token 失效重试（如果用了鉴权）——此处 auth_mode=none，不测 401；验证上游地址记入事件
    let page = control
        .query_events(mockproxyrs_core::domain::EventQuery {
            filter: mockproxyrs_core::domain::EventFilter {
                service_id: Some(svc.id.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        page.items
            .iter()
            .any(|e| e.upstream_address.as_deref()
                == Some(format!("127.0.0.1:{}", up_port).as_str()))
    );
    up_join.abort();
    fake.join.abort();
    control.shutdown().await;
}

#[tokio::test]
async fn nacos_auth_401_relogin_retry_once() {
    let fake = spawn_fake_nacos().await;
    // 先让测试服务器启用鉴权模式
    let control = new_control().await;
    let conn = control
        .upsert_nacos_connection(UpsertNacosConnectionInput {
            id: None,
            key: "auth".into(),
            name: "auth".into(),
            server_addr: fake.url(),
            namespace: Some("dev-real".into()),
            group_name: Some("DEFAULT_GROUP".into()),
            environment: Some(NacosEnvironment::Dev),
            auth_mode: Some(NacosAuthMode::UsernamePassword),
            username: Some("nacos".into()),
            password: Some("nacos-pass".into()),
            password_env: None,
            access_token: None,
            access_token_env: None,
            tls_verify: None,
            timeout_ms: Some(2000),
        })
        .await
        .unwrap();
    let svc = control
        .create_service(CreateServiceInput {
            key: Some("order2".into()),
            name: "order2".into(),
            listen_addr: "127.0.0.1:0".into(),
            upstream: Some(UpstreamConfig::Nacos {
                connection_id: conn.id.clone(),
                service_name: "b-service".into(),
                namespace: Some("dev-real".into()),
                group: Some("DEFAULT_GROUP".into()),
                healthy_only: true,
                cache_ttl_ms: 5000,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let started = control.start_service(&svc.id).await.unwrap();
    let port = bound_port(&started);
    fake.set_hosts(vec![serde_json::json!({"ip": "127.0.0.1", "port": 1, "weight": 1.0, "healthy": true, "enabled": true, "metadata": {}})]);
    fake.state.lock().unwrap().reject_token_once = true;
    let r = send(port, "GET", "/api", &[], None).await.unwrap();
    // 第一次 list 返回 403 → 重新登录后重试一次；之后转发到 127.0.0.1:1 失败 → 502 UPSTREAM_UNREACHABLE
    assert_eq!(r.status, 502);
    assert_eq!(r.json()["error"], "UPSTREAM_UNREACHABLE");
    let login_count = fake.state.lock().unwrap().login_count;
    assert!(
        login_count >= 2,
        "should relogin after token rejection, got {}",
        login_count
    );
    fake.join.abort();
    control.shutdown().await;
}
