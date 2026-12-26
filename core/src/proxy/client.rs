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

//! 上游 HTTP 客户端（纯 Rust rustls TLS、超时与有界响应体）

use std::sync::Arc;
use std::time::Duration;

use bytes::BytesMut;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Request, Response};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as RustlsError, SignatureScheme};

use crate::domain::HeaderEntry;

const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

#[derive(Debug, Clone)]
pub struct UpstreamRequest {
    pub method: Method,
    pub path_and_query: String,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub base_url: String,
    pub tls_verify: bool,
    pub connect_timeout_ms: u64,
    pub read_timeout_ms: u64,
    pub max_response_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct UpstreamResponse {
    pub status: u16,
    pub headers: Vec<HeaderEntry>,
    pub body: Bytes,
    pub address: String,
    pub declared_content_length: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum UpstreamError {
    InvalidUrl(String),
    Unreachable(String),
    Timeout(String),
    ResponseTooLarge,
}

impl std::fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpstreamError::InvalidUrl(m) => write!(f, "invalid upstream url: {}", m),
            UpstreamError::Unreachable(m) => write!(f, "upstream unreachable: {}", m),
            UpstreamError::Timeout(m) => write!(f, "upstream timeout: {}", m),
            UpstreamError::ResponseTooLarge => f.write_str("upstream response too large"),
        }
    }
}

/// 接受任意证书的 TLS verifier（仅 tls_verify=false 时显式使用）
#[derive(Debug)]
struct NoVerifier;

impl ServerCertVerifier for NoVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
        ]
    }
}

/// 上游请求客户端
#[derive(Clone)]
pub struct UpstreamClient {
    http: Client<HttpConnector, Full<Bytes>>,
    https_verified: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
    https_insecure: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
}

impl std::fmt::Debug for UpstreamClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UpstreamClient")
    }
}

impl Default for UpstreamClient {
    fn default() -> Self {
        Self::new()
    }
}

impl UpstreamClient {
    // ring 是当前编译进来的唯一 CryptoProvider；rustls 0.23.48+ 标它 deprecated（无后量子算法），
    // 本项目只需要 TLS 1.2/1.3 与标准证书链验证，暂不切换 provider。
    #[allow(deprecated)]
    pub fn new() -> Self {
        #[allow(deprecated)]
        let ring_provider = rustls::crypto::ring::default_provider();
        let _ = ring_provider.clone().install_default();
        let provider = Arc::new(ring_provider);
        let http = Client::builder(TokioExecutor::new()).build_http();

        let verified_connector = HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(provider.clone())
            .expect("ring provider supports default protocol versions")
            .https_or_http()
            .enable_http1()
            .build();
        let https_verified = Client::builder(TokioExecutor::new()).build(verified_connector);

        let insecure_config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("ring provider supports default protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerifier))
            .with_no_client_auth();
        let insecure_connector = HttpsConnectorBuilder::new()
            .with_tls_config(insecure_config)
            .https_or_http()
            .enable_http1()
            .build();
        let https_insecure = Client::builder(TokioExecutor::new()).build(insecure_connector);

        Self {
            http,
            https_verified,
            https_insecure,
        }
    }

    pub async fn forward(&self, req: UpstreamRequest) -> Result<UpstreamResponse, UpstreamError> {
        let (uri, host_header) = build_forward_uri(&req.base_url, &req.path_and_query)?;
        let mut headers = req.headers;
        strip_hop_by_hop_headers(&mut headers);
        headers.remove(hyper::header::CONTENT_LENGTH);
        headers.remove(hyper::header::HOST);
        let host_value = HeaderValue::from_str(&host_header)
            .map_err(|e| UpstreamError::InvalidUrl(format!("invalid host: {}", e)))?;
        headers.insert(hyper::header::HOST, host_value);
        let mut builder = Request::builder().method(req.method).uri(uri);
        if let Some(h) = builder.headers_mut() {
            *h = headers;
        }
        let request = builder
            .body(Full::new(req.body))
            .map_err(|e| UpstreamError::InvalidUrl(e.to_string()))?;
        let address = host_header;
        let response = self
            .send(
                request,
                req.base_url.starts_with("https://"),
                req.tls_verify,
                req.connect_timeout_ms,
            )
            .await?;
        self.collect_response(
            response,
            req.read_timeout_ms,
            req.max_response_bytes,
            address,
        )
        .await
    }

    /// 简单绝对 URL 请求（Nacos OpenAPI 使用）
    pub async fn simple_request(
        &self,
        method: Method,
        url: &str,
        headers: HeaderMap,
        body: Option<Bytes>,
        tls_verify: bool,
        connect_timeout_ms: u64,
        read_timeout_ms: u64,
        max_response_bytes: usize,
    ) -> Result<UpstreamResponse, UpstreamError> {
        let parsed = url::Url::parse(url)
            .map_err(|e| UpstreamError::InvalidUrl(format!("{}: {}", url, e)))?;
        if parsed.scheme() != "http" && parsed.scheme() != "https" {
            return Err(UpstreamError::InvalidUrl(
                "only http/https are supported".into(),
            ));
        }
        let is_https = parsed.scheme() == "https";
        let uri: hyper::Uri = url
            .parse()
            .map_err(|e| UpstreamError::InvalidUrl(format!("invalid uri: {}", e)))?;
        let address = format!(
            "{}:{}",
            parsed.host_str().unwrap_or(""),
            parsed.port_or_known_default().unwrap_or(80)
        );
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(h) = builder.headers_mut() {
            *h = headers;
        }
        let request = builder
            .body(Full::new(body.unwrap_or_default()))
            .map_err(|e| UpstreamError::InvalidUrl(e.to_string()))?;
        let response = self
            .send(request, is_https, tls_verify, connect_timeout_ms)
            .await?;
        self.collect_response(response, read_timeout_ms, max_response_bytes, address)
            .await
    }

    async fn send(
        &self,
        request: Request<Full<Bytes>>,
        is_https: bool,
        verify: bool,
        connect_timeout_ms: u64,
    ) -> Result<Response<Incoming>, UpstreamError> {
        let timeout = Duration::from_millis(connect_timeout_ms.max(1));
        let fut = async {
            if is_https {
                if verify {
                    self.https_verified.request(request).await
                } else {
                    self.https_insecure.request(request).await
                }
            } else {
                self.http.request(request).await
            }
        };
        match tokio::time::timeout(timeout, fut).await {
            Err(_) => Err(UpstreamError::Timeout(format!(
                "upstream request timed out after {}ms",
                connect_timeout_ms.max(1)
            ))),
            Ok(Err(e)) => {
                let text = e.to_string();
                if text.contains("timed out") || text.contains("timeout") {
                    Err(UpstreamError::Timeout(text))
                } else {
                    Err(UpstreamError::Unreachable(text))
                }
            }
            Ok(Ok(resp)) => Ok(resp),
        }
    }

    async fn collect_response(
        &self,
        response: Response<Incoming>,
        read_timeout_ms: u64,
        max_bytes: usize,
        address: String,
    ) -> Result<UpstreamResponse, UpstreamError> {
        let (parts, mut body) = response.into_parts();
        let status = parts.status.as_u16();
        let declared_content_length = parts
            .headers
            .get(hyper::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let mut headers = Vec::new();
        for (name, value) in parts.headers.iter() {
            let lower = name.as_str().to_ascii_lowercase();
            if HOP_BY_HOP.contains(&lower.as_str()) || lower == "content-length" {
                continue;
            }
            headers.push(HeaderEntry::new(
                name.as_str(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            ));
        }
        // 剔除 Connection 头声明的额外 hop-by-hop
        let connection_listed: Vec<String> = parts
            .headers
            .get_all(hyper::header::CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if !connection_listed.is_empty() {
            headers.retain(|h| !connection_listed.contains(&h.name.to_ascii_lowercase()));
        }
        let timeout = Duration::from_millis(read_timeout_ms.max(1));
        let mut buf = BytesMut::new();
        loop {
            let frame = match tokio::time::timeout(timeout, body.frame()).await {
                Err(_) => {
                    return Err(UpstreamError::Timeout(format!(
                        "upstream response timed out after {}ms",
                        read_timeout_ms.max(1)
                    )));
                }
                Ok(frame) => frame,
            };
            match frame {
                None => break,
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        if buf.len() + data.len() > max_bytes {
                            return Err(UpstreamError::ResponseTooLarge);
                        }
                        buf.extend_from_slice(&data);
                    }
                }
                Some(Err(e)) => {
                    return Err(UpstreamError::Unreachable(format!(
                        "upstream body error: {}",
                        e
                    )));
                }
            }
        }
        Ok(UpstreamResponse {
            status,
            headers,
            body: buf.freeze(),
            address,
            declared_content_length,
        })
    }
}

/// 移除 hop-by-hop 及 Connection 声明的请求头
pub fn strip_hop_by_hop_headers(headers: &mut HeaderMap) {
    let connection_listed: Vec<String> = headers
        .get_all(hyper::header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    for name in HOP_BY_HOP {
        headers.remove(*name);
    }
    for name in connection_listed {
        if let Ok(name) = HeaderName::from_bytes(name.as_bytes()) {
            headers.remove(name);
        }
    }
}

/// 构建转发用的完整 URI 与 Host 头；保留 base path，拒绝 query/fragment/userinfo
pub fn build_forward_uri(
    base_url: &str,
    path_and_query: &str,
) -> Result<(hyper::Uri, String), UpstreamError> {
    let base = url::Url::parse(base_url)
        .map_err(|e| UpstreamError::InvalidUrl(format!("{}: {}", base_url, e)))?;
    if base.scheme() != "http" && base.scheme() != "https" {
        return Err(UpstreamError::InvalidUrl(
            "only http/https upstreams are supported".into(),
        ));
    }
    if base.query().is_some() || base.fragment().is_some() {
        return Err(UpstreamError::InvalidUrl(
            "upstream base url must not contain query or fragment".into(),
        ));
    }
    if !base.username().is_empty() || base.password().is_some() {
        return Err(UpstreamError::InvalidUrl(
            "upstream base url must not contain userinfo".into(),
        ));
    }
    let host = base
        .host_str()
        .ok_or_else(|| UpstreamError::InvalidUrl("upstream url has no host".into()))?;
    let host_for_header = if host.contains(':') && !host.starts_with('[') {
        format!("[{}]", host)
    } else {
        host.to_string()
    };
    let host_header = match base.port() {
        Some(port) => format!("{}:{}", host_for_header, port),
        None => host_for_header,
    };
    let base_path = base.path().trim_end_matches('/');
    let incoming = if path_and_query.starts_with('/') {
        path_and_query.to_string()
    } else {
        format!("/{}", path_and_query)
    };
    let full = format!(
        "{}://{}{}{}",
        base.scheme(),
        host_header,
        base_path,
        incoming
    );
    let uri: hyper::Uri = full
        .parse()
        .map_err(|e| UpstreamError::InvalidUrl(format!("{}: {}", full, e)))?;
    Ok((uri, host_header))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_forward_uri_joins_base_path_and_query() {
        let (uri, host) = build_forward_uri("http://h:8080/api", "/users?x=1").unwrap();
        assert_eq!(uri.to_string(), "http://h:8080/api/users?x=1");
        assert_eq!(host, "h:8080");
        let (uri, host) = build_forward_uri("http://h/", "/users").unwrap();
        assert_eq!(uri.to_string(), "http://h/users");
        assert_eq!(host, "h");
        // 保留 percent-encoding
        let (uri, _) = build_forward_uri("https://example.com/base", "/a%20b?q=%E4%B8%AD").unwrap();
        assert_eq!(
            uri.to_string(),
            "https://example.com/base/a%20b?q=%E4%B8%AD"
        );
    }

    #[test]
    fn test_build_forward_uri_rejects_query_userinfo() {
        assert!(build_forward_uri("http://h/api?x=1", "/a").is_err());
        assert!(build_forward_uri("http://user:pass@h/api", "/a").is_err());
        assert!(build_forward_uri("ftp://h/api", "/a").is_err());
    }

    #[test]
    fn test_upstream_client_constructs() {
        let _client = UpstreamClient::new();
    }
}
