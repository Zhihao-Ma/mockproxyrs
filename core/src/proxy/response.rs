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

//! 结构化响应构建、header 校验与代理错误体（RSP-01/06/07）

use base64::Engine as _;
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::{HeaderName, HeaderValue};
use hyper::{Response, StatusCode};

use crate::domain::{Charset, FaultConfig, HeaderEntry, MockResponseSpec};
use crate::mock::ScriptBody;

pub const RESERVED_RESPONSE_HEADERS: &[&str] = &[
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "upgrade",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseBuildError {
    pub code: &'static str,
    pub message: String,
}

impl ResponseBuildError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ResponseBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

#[derive(Debug, Clone)]
pub struct BuiltResponse {
    pub status: u16,
    /// 最终响应头（包含 Content-Type；HEAD 时包含 Content-Length）
    pub headers: Vec<HeaderEntry>,
    /// 实际发送的 body（HEAD 为空；204/304 忽略）
    pub body: Bytes,
    /// 逻辑 body（HEAD 时保留供事件/Content-Length 使用）
    pub logical_body_len: usize,
    pub effective_content_type: String,
    pub charset: Option<Charset>,
    pub warning: Option<String>,
}

pub fn validate_header(name: &str, value: &str) -> Result<(), ResponseBuildError> {
    if name.is_empty() {
        return Err(ResponseBuildError::new(
            "INVALID_HEADER",
            "header name is empty",
        ));
    }
    let lower = name.to_ascii_lowercase();
    if RESERVED_RESPONSE_HEADERS.contains(&lower.as_str()) {
        return Err(ResponseBuildError::new(
            "INVALID_HEADER",
            format!("header '{}' is reserved and cannot be set", name),
        ));
    }
    if HeaderName::from_bytes(name.as_bytes()).is_err() {
        return Err(ResponseBuildError::new(
            "INVALID_HEADER",
            format!("invalid header name: {}", name),
        ));
    }
    for b in value.bytes() {
        if b == b'\t' {
            continue;
        }
        if b < 0x20 || b == 0x7f {
            return Err(ResponseBuildError::new(
                "INVALID_HEADER",
                format!(
                    "header '{}' value contains invalid control characters",
                    name
                ),
            ));
        }
    }
    if HeaderValue::from_str(value).is_err() {
        return Err(ResponseBuildError::new(
            "INVALID_HEADER",
            format!("invalid header value for {}", name),
        ));
    }
    Ok(())
}

/// 从 headers 中提取第一个 Content-Type（不修改原数组）
pub fn content_type_of_headers(headers: &[HeaderEntry]) -> Option<String> {
    headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-type"))
        .map(|h| h.value.clone())
}

/// 校验并归一化 headers + contentType：返回 (非 content-type 头列表, 有效 contentType)
pub fn normalize_content_type(
    headers: &[HeaderEntry],
    explicit: Option<&str>,
) -> Result<(Vec<HeaderEntry>, Option<String>), ResponseBuildError> {
    let mut out = Vec::with_capacity(headers.len());
    let mut header_ct: Option<String> = None;
    for h in headers {
        if h.name.eq_ignore_ascii_case("content-type") {
            if let Some(existing) = &header_ct {
                if existing.trim() != h.value.trim() {
                    return Err(ResponseBuildError::new(
                        "INVALID_HEADER",
                        "conflicting multiple content-type headers",
                    ));
                }
            } else {
                header_ct = Some(h.value.clone());
            }
            continue;
        }
        validate_header(&h.name, &h.value)?;
        out.push(h.clone());
    }
    if let (Some(a), Some(b)) = (explicit, &header_ct)
        && a.trim() != b.trim()
    {
        return Err(ResponseBuildError::new(
            "INVALID_HEADER",
            "content-type header conflicts with contentType field",
        ));
    }
    let ct = explicit.map(|s| s.to_string()).or(header_ct);
    Ok((out, ct))
}

/// 安全校验响应规格（保存时调用）
pub fn validate_response_spec(
    spec: &MockResponseSpec,
    profile_default: Option<Charset>,
) -> Result<(), ResponseBuildError> {
    if !(200..=599).contains(&spec.status) {
        return Err(ResponseBuildError::new(
            "INVALID_RESPONSE",
            format!(
                "status must be a final HTTP status between 200 and 599 (got {})",
                spec.status
            ),
        ));
    }
    let (_, content_type) = normalize_content_type(&spec.headers, spec.content_type.as_deref())?;
    let charset =
        MockResponseSpec::resolve_charset(content_type.as_deref(), spec.charset, profile_default)
            .map_err(|e| ResponseBuildError::new("INVALID_RESPONSE", e))?;

    if spec.kind == crate::domain::ResponseKind::Static {
        let body_has_content = match spec.body_encoding {
            crate::domain::BodyEncoding::Text => !spec.body.is_empty(),
            crate::domain::BodyEncoding::Base64 => !spec.body.trim().is_empty(),
        };
        if matches!(spec.status, 204 | 304) && body_has_content {
            return Err(ResponseBuildError::new(
                "INVALID_RESPONSE",
                format!("status {} must not have a non-empty body", spec.status),
            ));
        }
        match spec.body_encoding {
            crate::domain::BodyEncoding::Text => {
                if let Some(cs) = Charset::parse(charset.as_str()) {
                    let res = match cs {
                        Charset::Utf8 => Ok(()),
                        Charset::Gbk => {
                            crate::mock::crypto::encode_charset(&spec.body, "gbk").map(|_| ())
                        }
                        Charset::Gb18030 => {
                            crate::mock::crypto::encode_charset(&spec.body, "gb18030").map(|_| ())
                        }
                    };
                    res.map_err(|e| ResponseBuildError::new("INVALID_RESPONSE", e.to_string()))?;
                }
            }
            crate::domain::BodyEncoding::Base64 => {
                base64::engine::general_purpose::STANDARD
                    .decode(spec.body.trim())
                    .map_err(|e| {
                        ResponseBuildError::new(
                            "INVALID_BASE64",
                            format!("invalid base64 body: {}", e),
                        )
                    })?;
            }
        }
    }
    Ok(())
}

pub fn validate_fault(fault: &FaultConfig) -> Result<(), ResponseBuildError> {
    match fault {
        FaultConfig::StatusError {
            status,
            headers,
            content_type,
            charset,
            ..
        } => {
            if !(200..=599).contains(status) {
                return Err(ResponseBuildError::new(
                    "INVALID_RESPONSE",
                    "fault status must be between 200 and 599",
                ));
            }
            let (_, ct) = normalize_content_type(headers, content_type.as_deref())?;
            MockResponseSpec::resolve_charset(ct.as_deref(), *charset, None)
                .map_err(|e| ResponseBuildError::new("INVALID_RESPONSE", e))?;
            Ok(())
        }
        FaultConfig::Timeout { delay_ms } | FaultConfig::ConnectionReset { delay_ms } => {
            if *delay_ms > 60_000 {
                return Err(ResponseBuildError::new(
                    "INVALID_FAULT",
                    "fault delay_ms must be <= 60000",
                ));
            }
            Ok(())
        }
        FaultConfig::Malformed {
            status,
            content_type,
            ..
        }
        | FaultConfig::Truncated {
            status,
            content_type,
            ..
        } => {
            if !(200..=599).contains(status) {
                return Err(ResponseBuildError::new(
                    "INVALID_RESPONSE",
                    "fault status must be between 200 and 599",
                ));
            }
            let _ = content_type;
            Ok(())
        }
    }
}

fn encode_text(text: &str, charset: Charset) -> Result<Vec<u8>, ResponseBuildError> {
    match charset {
        Charset::Utf8 => Ok(text.as_bytes().to_vec()),
        Charset::Gbk => crate::mock::crypto::encode_charset(text, "gbk")
            .map_err(|e| ResponseBuildError::new("INVALID_RESPONSE", e.to_string())),
        Charset::Gb18030 => crate::mock::crypto::encode_charset(text, "gb18030")
            .map_err(|e| ResponseBuildError::new("INVALID_RESPONSE", e.to_string())),
    }
}

/// 统一构建响应：body 为文本（按 charset 编码）或原始字节
#[allow(clippy::too_many_arguments)]
pub fn build_from_parts(
    status: u16,
    headers: &[HeaderEntry],
    content_type: Option<&str>,
    explicit_charset: Option<Charset>,
    body: ScriptBody,
    profile_default: Option<Charset>,
    is_head: bool,
) -> Result<BuiltResponse, ResponseBuildError> {
    if !(200..=599).contains(&status) {
        return Err(ResponseBuildError::new(
            "INVALID_RESPONSE",
            format!("status must be between 200 and 599 (got {})", status),
        ));
    }
    let (mut out_headers, ct) = normalize_content_type(headers, content_type)?;
    let charset =
        MockResponseSpec::resolve_charset(ct.as_deref(), explicit_charset, profile_default)
            .map_err(|e| ResponseBuildError::new("INVALID_RESPONSE", e))?;
    let is_raw_bytes = matches!(body, ScriptBody::Bytes(_));
    let mut response_body = match body {
        ScriptBody::Text(text) => Bytes::from(encode_text(&text, charset)?),
        ScriptBody::Bytes(bytes) => Bytes::from(bytes),
    };
    let mut warning = None;
    if matches!(status, 204 | 304) && !response_body.is_empty() {
        warning = Some(format!(
            "status {} requires empty body; body was ignored at runtime",
            status
        ));
        response_body = Bytes::new();
    }
    let ct_has_charset = ct
        .as_deref()
        .map(|v| {
            MockResponseSpec::content_type_charset(v)
                .ok()
                .flatten()
                .is_some()
        })
        .unwrap_or(false);
    let effective_content_type = match ct {
        Some(ct) => {
            if !ct_has_charset && !is_raw_bytes {
                format!(
                    "{}; charset={}",
                    ct.trim_end_matches(';').trim_end(),
                    charset.content_type_name()
                )
            } else {
                ct
            }
        }
        None => {
            if is_raw_bytes {
                "application/json".to_string()
            } else {
                format!("application/json;charset={}", charset.content_type_name())
            }
        }
    };
    out_headers.push(HeaderEntry::new(
        "Content-Type",
        effective_content_type.clone(),
    ));
    let logical_body_len = response_body.len();
    let final_body = if is_head {
        if matches!(status, 204 | 304) {
            Bytes::new()
        } else {
            out_headers.push(HeaderEntry::new(
                "Content-Length",
                logical_body_len.to_string(),
            ));
            Bytes::new()
        }
    } else {
        response_body
    };
    Ok(BuiltResponse {
        status,
        headers: out_headers,
        body: final_body,
        logical_body_len,
        effective_content_type,
        charset: Some(charset),
        warning,
    })
}

/// 从结构化规格构建响应（静态 Mock / 故障 StatusError）
pub fn build_from_spec(
    spec: &MockResponseSpec,
    profile_default: Option<Charset>,
    is_head: bool,
) -> Result<BuiltResponse, ResponseBuildError> {
    let body = match spec.body_encoding {
        crate::domain::BodyEncoding::Text => ScriptBody::Text(spec.body.clone()),
        crate::domain::BodyEncoding::Base64 => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(spec.body.trim())
                .map_err(|e| {
                    ResponseBuildError::new("INVALID_BASE64", format!("invalid base64 body: {}", e))
                })?;
            ScriptBody::Bytes(bytes)
        }
    };
    // 注意：base64 原始字节不能走 Text 编码路径；build_from_parts 根据 ScriptBody::Bytes 处理
    // 但 charset 显式值与 contentType 仍要校验；使用 spec.content_type 与 spec.charset
    build_from_parts(
        spec.status,
        &spec.headers,
        spec.content_type.as_deref(),
        spec.charset,
        body,
        profile_default,
        is_head,
    )
}

pub fn built_to_http(built: &BuiltResponse) -> Response<Full<Bytes>> {
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(built.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR));
    for h in &built.headers {
        builder = builder.header(h.name.as_str(), h.value.as_str());
    }
    builder
        .body(Full::new(built.body.clone()))
        .expect("validated response headers")
}

/// 代理生成的错误响应体
pub fn proxy_error_json(code: &str, message: &str, request_id: &str) -> String {
    serde_json::json!({
        "code": status_for_error_code(code),
        "error": code,
        "message": message,
        "requestId": request_id,
    })
    .to_string()
}

pub fn status_for_error_code(code: &str) -> u16 {
    match code {
        "NO_ROUTE" => 404,
        "BODY_TOO_LARGE" => 413,
        "UPSTREAM_UNREACHABLE" | "UPSTREAM_RESPONSE_TOO_LARGE" => 502,
        "UPSTREAM_TIMEOUT" => 504,
        "NACOS_NO_UPSTREAM_INSTANCE" | "NACOS_UPSTREAM_UNAVAILABLE" | "SCRIPT_BUSY" => 503,
        "SCENARIO_NOT_FOUND" => 400,
        _ => 500,
    }
}

pub fn build_error_response(
    status: u16,
    code: &str,
    message: &str,
    request_id: &str,
) -> (Response<Full<Bytes>>, Vec<HeaderEntry>, String) {
    let body = proxy_error_json(code, message, request_id);
    let headers = vec![HeaderEntry::new(
        "Content-Type",
        "application/json;charset=UTF-8",
    )];
    let mut builder = Response::builder().status(status);
    for h in &headers {
        builder = builder.header(h.name.as_str(), h.value.as_str());
    }
    let response = builder
        .body(Full::new(Bytes::from(body.clone())))
        .expect("error response is valid");
    (response, headers, body)
}

/// 故障 StatusError / Malformed / Truncated 转换为规格
pub fn fault_to_spec(fault: &FaultConfig) -> Option<MockResponseSpec> {
    match fault {
        FaultConfig::StatusError {
            status,
            headers,
            content_type,
            charset,
            body,
        } => Some(MockResponseSpec {
            kind: crate::domain::ResponseKind::Static,
            status: *status,
            headers: headers.clone(),
            content_type: content_type.clone(),
            charset: *charset,
            body_encoding: crate::domain::BodyEncoding::Text,
            body: body.clone().unwrap_or_default(),
        }),
        FaultConfig::Malformed {
            status,
            content_type,
            body,
        } => Some(MockResponseSpec {
            kind: crate::domain::ResponseKind::Static,
            status: *status,
            headers: Vec::new(),
            content_type: Some(content_type.clone()),
            charset: None,
            body_encoding: crate::domain::BodyEncoding::Text,
            body: body.clone(),
        }),
        FaultConfig::Truncated {
            status,
            content_type,
            body,
            ..
        } => Some(MockResponseSpec {
            kind: crate::domain::ResponseKind::Static,
            status: *status,
            headers: Vec::new(),
            content_type: Some(content_type.clone()),
            charset: None,
            body_encoding: crate::domain::BodyEncoding::Text,
            body: body.clone(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ResponseKind;

    #[test]
    fn test_build_static_response_charset_and_headers() {
        let spec = MockResponseSpec {
            kind: ResponseKind::Static,
            status: 201,
            headers: vec![
                HeaderEntry::new("Set-Cookie", "a=1"),
                HeaderEntry::new("Set-Cookie", "b=2"),
            ],
            content_type: Some("application/xml".into()),
            charset: Some(Charset::Gbk),
            body_encoding: crate::domain::BodyEncoding::Text,
            body: "中文".into(),
        };
        let built = build_from_spec(&spec, None, false).unwrap();
        assert_eq!(built.status, 201);
        assert_eq!(built.charset, Some(Charset::Gbk));
        assert!(
            built
                .headers
                .iter()
                .any(|h| h.name == "Content-Type" && h.value == "application/xml; charset=GBK")
        );
        assert_eq!(
            built
                .headers
                .iter()
                .filter(|h| h.name == "Set-Cookie")
                .count(),
            2
        );
        assert_eq!(
            crate::mock::crypto::decode_charset(&built.body, "gbk").unwrap(),
            "中文"
        );
    }

    #[test]
    fn test_head_keeps_content_length_without_body() {
        let spec = MockResponseSpec::legacy_static("hello");
        let built = build_from_spec(&spec, None, true).unwrap();
        assert!(built.body.is_empty());
        assert_eq!(built.logical_body_len, 5);
        assert!(
            built
                .headers
                .iter()
                .any(|h| h.name == "Content-Length" && h.value == "5")
        );
    }

    #[test]
    fn test_validation_rejects_reserved_and_bad_status() {
        let mut spec = MockResponseSpec::legacy_static("x");
        spec.headers
            .push(HeaderEntry::new("Transfer-Encoding", "chunked"));
        assert_eq!(
            validate_response_spec(&spec, None).unwrap_err().code,
            "INVALID_HEADER"
        );
        let mut spec = MockResponseSpec::legacy_static("x");
        spec.status = 101;
        assert_eq!(
            validate_response_spec(&spec, None).unwrap_err().code,
            "INVALID_RESPONSE"
        );
    }

    #[test]
    fn test_base64_body_is_not_reencoded() {
        let raw = vec![0xff, 0xfe, 0x00];
        let spec = MockResponseSpec {
            kind: ResponseKind::Static,
            status: 200,
            headers: vec![],
            content_type: Some("application/octet-stream".into()),
            charset: None,
            body_encoding: crate::domain::BodyEncoding::Base64,
            body: base64::engine::general_purpose::STANDARD.encode(&raw),
        };
        let built = build_from_spec(&spec, None, false).unwrap();
        assert_eq!(built.body.as_ref(), raw.as_slice());
    }
}
