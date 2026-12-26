//! M1 验收测试公共工具
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::HeaderMap;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

use mockproxyrs_core::control::service::ControlService;
use mockproxyrs_core::control::types::RuleFields;
use mockproxyrs_core::domain::{
    BodyEncoding, Charset, HeaderEntry, MockResponseSpec, MockServiceDetail, ResponseKind,
};
use mockproxyrs_core::proxy::UpstreamClient;
use mockproxyrs_core::repository::SqliteRepository;

pub fn temp_data_dir(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("mockproxyrs-test-{}-{}", tag, uuid::Uuid::new_v4()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub async fn new_control() -> Arc<ControlService> {
    new_control_with_dir(temp_data_dir("mem")).await
}

pub async fn new_control_with_dir(dir: PathBuf) -> Arc<ControlService> {
    let repo = Arc::new(SqliteRepository::in_memory().unwrap());
    ControlService::new(repo, dir).await.unwrap()
}

pub async fn new_file_control(dir: PathBuf) -> Arc<ControlService> {
    let repo = Arc::new(SqliteRepository::new(dir.join("data.db")).unwrap());
    ControlService::new(repo, dir).await.unwrap()
}

pub fn static_response(status: u16, body: &str) -> MockResponseSpec {
    MockResponseSpec {
        kind: ResponseKind::Static,
        status,
        headers: Vec::new(),
        content_type: Some("application/json".into()),
        charset: Some(Charset::Utf8),
        body_encoding: BodyEncoding::Text,
        body: body.to_string(),
    }
}

pub fn rule_fields(pattern: &str, method: &str, response: MockResponseSpec) -> RuleFields {
    RuleFields {
        url_pattern: Some(pattern.to_string()),
        method: Some(method.to_string()),
        enabled: Some(true),
        response: Some(response),
        ..Default::default()
    }
}

pub async fn create_and_start_service(
    control: &ControlService,
    name: &str,
    upstream: Option<mockproxyrs_core::domain::UpstreamConfig>,
) -> MockServiceDetail {
    let input = mockproxyrs_core::control::types::CreateServiceInput {
        name: name.to_string(),
        listen_addr: "127.0.0.1:0".to_string(),
        upstream,
        ..Default::default()
    };
    let svc = control.create_service(input).await.unwrap();
    control.start_service(&svc.id).await.unwrap()
}

pub fn bound_port(view: &MockServiceDetail) -> u16 {
    view.bound_addr
        .as_deref()
        .expect("service bound addr")
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

pub fn base_url(port: u16) -> String {
    format!("http://127.0.0.1:{}", port)
}

#[derive(Debug)]
pub struct TestResponse {
    pub status: u16,
    pub headers: Vec<HeaderEntry>,
    pub body: Bytes,
    /// 上游客户端剥离了 Content-Length，单独保留声明值
    pub declared_content_length: Option<u64>,
}

impl TestResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
            .collect()
    }
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

pub async fn send(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<TestResponse, String> {
    let client = UpstreamClient::new();
    let mut map = HeaderMap::new();
    for (k, v) in headers {
        map.insert(
            hyper::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
            hyper::header::HeaderValue::from_str(v).unwrap(),
        );
    }
    let method = Method::from_bytes(method.to_uppercase().as_bytes()).unwrap();
    let url = format!("{}{}", base_url(port), path);
    let resp = client
        .simple_request(
            method,
            &url,
            map,
            body.map(Bytes::copy_from_slice),
            true,
            5000,
            5000,
            8 * 1024 * 1024,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(TestResponse {
        status: resp.status,
        headers: resp.headers,
        body: resp.body,
        declared_content_length: resp.declared_content_length,
    })
}

/// 启动一个最小 HTTP 上游/桩服务，返回端口与任务句柄
pub async fn spawn_http_server<F>(handler: F) -> (u16, tokio::task::JoinHandle<()>)
where
    F: Fn(Request<Incoming>) -> Response<Full<Bytes>> + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Arc::new(handler);
    let join = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let handler = handler.clone();
            tokio::spawn(async move {
                let io = TokioIo::new(stream);
                let service = service_fn(move |req| {
                    let handler = handler.clone();
                    async move { Ok::<_, std::convert::Infallible>(handler(req)) }
                });
                let _ = http1::Builder::new().serve_connection(io, service).await;
            });
        }
    });
    (port, join)
}

pub fn text_response(
    status: u16,
    content_type: &str,
    body: impl Into<Bytes>,
) -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap())
        .header("content-type", content_type)
        .body(Full::new(body.into()))
        .unwrap()
}
