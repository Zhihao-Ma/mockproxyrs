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

//! MCP Streamable HTTP 传输（仅回环监听 + Host/Origin 校验，MCP-06）

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{CONTENT_TYPE, HOST, HeaderValue, ORIGIN};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use log::{error, info};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::error::{MockproxyrsError, Result};

use super::protocol::handle_message;
use super::tools::McpTools;

pub use crate::domain::DEFAULT_MCP_PORT;
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    pub running: bool,
    pub port: Option<u16>,
    pub url: Option<String>,
}

impl McpStatus {
    pub fn stopped() -> Self {
        Self {
            running: false,
            port: None,
            url: None,
        }
    }
    pub fn running(addr: SocketAddr) -> Self {
        Self {
            running: true,
            port: Some(addr.port()),
            url: Some(endpoint_url(addr.port())),
        }
    }
}

pub fn endpoint_url(port: u16) -> String {
    format!("http://127.0.0.1:{}/mcp", port)
}

/// 运行中的 MCP HTTP 服务器句柄
pub struct McpHttpServer {
    pub addr: SocketAddr,
    pub shutdown_tx: watch::Sender<bool>,
    join: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl McpHttpServer {
    pub async fn start(addr: SocketAddr, tools: Arc<McpTools>) -> Result<Self> {
        if !addr.ip().is_loopback() {
            return Err(MockproxyrsError::InvalidAddress(
                "MCP server may only bind to loopback addresses".into(),
            ));
        }
        let listener = TcpListener::bind(addr)
            .await
            .map_err(MockproxyrsError::Io)?;
        let addr = listener.local_addr().map_err(MockproxyrsError::Io)?;
        info!("MCP server listening on {}", addr);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let join = tokio::spawn(serve(listener, tools, shutdown_rx));
        Ok(Self {
            addr,
            shutdown_tx,
            join: tokio::sync::Mutex::new(Some(join)),
        })
    }

    pub async fn stop(&self, timeout: Duration) {
        let _ = self.shutdown_tx.send(true);
        let join = self.join.lock().await.take();
        if let Some(mut join) = join
            && tokio::time::timeout(timeout, &mut join).await.is_err()
        {
            join.abort();
        }
    }
}

async fn serve(
    listener: TcpListener,
    tools: Arc<McpTools>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let io = TokioIo::new(stream);
                        let tools = tools.clone();
                        let mut conn_shutdown = shutdown_rx.clone();
                        tokio::spawn(async move {
                            let service = service_fn(move |req| {
                                let tools = tools.clone();
                                async move { handle(req, tools, port).await }
                            });
                            tokio::select! {
                                result = http1::Builder::new().serve_connection(io, service) => {
                                    if let Err(err) = result {
                                        error!("Error serving MCP connection: {:?}", err);
                                    }
                                }
                                _ = conn_shutdown.changed() => {}
                            }
                        });
                    }
                    Err(e) => error!("Error accepting MCP connection: {}", e),
                }
            }
            _ = shutdown_rx.changed() => break,
        }
    }
}

fn host_allowed(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else { return false };
    let h = host.trim().to_ascii_lowercase();
    h == format!("127.0.0.1:{}", port)
        || h == format!("localhost:{}", port)
        || h == format!("[::1]:{}", port)
}

fn origin_allowed(origin: &str) -> bool {
    if origin.eq_ignore_ascii_case("null") {
        return false;
    }
    let lower = origin.to_ascii_lowercase();
    for prefix in ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"] {
        if let Some(rest) = lower.strip_prefix(prefix)
            && !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

async fn handle(
    req: Request<hyper::body::Incoming>,
    tools: Arc<McpTools>,
    port: u16,
) -> std::result::Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = req.into_parts();
    let path = parts.uri.path();
    // 传输安全：先校验 Host/Origin，再读请求体
    let host = parts.headers.get(HOST).and_then(|v| v.to_str().ok());
    if host.is_none() {
        return Ok(json_status(
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST",
            "Host header is required",
        ));
    }
    if !host_allowed(host, port) {
        return Ok(json_status(
            StatusCode::FORBIDDEN,
            "FORBIDDEN_HOST",
            "Host header is not allowed",
        ));
    }
    if let Some(origin) = parts.headers.get(ORIGIN) {
        let allowed = origin.to_str().map(origin_allowed).unwrap_or(false);
        if !allowed {
            return Ok(json_status(
                StatusCode::FORBIDDEN,
                "FORBIDDEN_ORIGIN",
                "Origin is not allowed",
            ));
        }
    }
    if path != "/mcp" && path != "/" {
        return Ok(index_not_found());
    }
    match parts.method {
        Method::POST => {
            let bytes = match Limited::new(body, MAX_BODY_BYTES).collect().await {
                Ok(collected) => collected.to_bytes(),
                Err(_) => {
                    return Ok(text_response(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "Request body too large",
                    ));
                }
            };
            let raw = String::from_utf8_lossy(&bytes);
            match handle_message(&raw, &tools).await {
                None => Ok(Response::builder()
                    .status(StatusCode::ACCEPTED)
                    .body(Full::new(Bytes::new()))
                    .expect("static response")),
                Some(json) => Ok(json_response(json)),
            }
        }
        Method::DELETE => Ok(Response::builder()
            .status(StatusCode::OK)
            .body(Full::new(Bytes::new()))
            .expect("static response")),
        _ => Ok(text_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "Method not allowed",
        )),
    }
}

fn index_not_found() -> Response<Full<Bytes>> {
    text_response(StatusCode::NOT_FOUND, "Not found")
}

fn json_status(status: StatusCode, code: &str, message: &str) -> Response<Full<Bytes>> {
    let body = json!({"code": code, "message": message}).to_string();
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .body(Full::new(Bytes::from(body)))
        .expect("static response")
}

fn json_response(body: String) -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .body(Full::new(Bytes::from(body)))
        .expect("static response")
}

fn text_response(status: StatusCode, body: &'static str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(
            CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )
        .body(Full::new(Bytes::from_static(body.as_bytes())))
        .expect("static response")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_and_origin_validators() {
        assert!(host_allowed(Some("127.0.0.1:27120"), 27120));
        assert!(host_allowed(Some("LOCALHOST:27120"), 27120));
        assert!(host_allowed(Some("[::1]:27120"), 27120));
        assert!(!host_allowed(Some("evil.com:27120"), 27120));
        assert!(!host_allowed(Some("127.0.0.1:1"), 27120));
        assert!(!host_allowed(None, 27120));
        assert!(origin_allowed("http://127.0.0.1:5173"));
        assert!(origin_allowed("http://localhost:3000"));
        assert!(!origin_allowed("null"));
        assert!(!origin_allowed("https://evil.com"));
    }

    #[test]
    fn test_status_helpers() {
        let stopped = McpStatus::stopped();
        assert!(!stopped.running);
        let running = McpStatus::running("127.0.0.1:27120".parse().unwrap());
        assert_eq!(running.url.as_deref(), Some("http://127.0.0.1:27120/mcp"));
    }
}
