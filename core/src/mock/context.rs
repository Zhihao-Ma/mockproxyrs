use std::collections::BTreeMap;

use hyper::body::Bytes;

use std::sync::Arc;

use crate::domain::{Charset, MockResponseSpec};
use crate::mock::crypto::KeyResolver;

/// 脚本执行宿主上下文（默认响应、密钥解析、console 脱敏、超时）
#[derive(Clone)]
pub struct ScriptHostContext {
    pub default_response: MockResponseSpec,
    /// 已解析的默认 charset（defaultResponse.charset）
    pub default_charset: Charset,
    pub profile_id: Option<String>,
    pub key_resolver: Option<Arc<dyn KeyResolver>>,
    pub sensitive_values: Vec<String>,
    pub timeout_ms: u64,
}

impl Default for ScriptHostContext {
    fn default() -> Self {
        Self {
            default_response: MockResponseSpec::default(),
            default_charset: Charset::Utf8,
            profile_id: None,
            key_resolver: None,
            sensitive_values: Vec::new(),
            timeout_ms: 1000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestContext {
    pub request_id: String,
    pub method: String,
    pub url: String,
    pub path: String,
    /// 小写 header 名；同名多值按 ", " 聚合
    pub headers: BTreeMap<String, String>,
    /// UTF-8 lossy（旧兼容）
    pub body: String,
    /// 原始字节（用于 bodyBase64 / 精确验签）
    pub body_raw: Bytes,
    pub charset: Option<Charset>,
    pub profile_id: Option<String>,
    pub query: BTreeMap<String, String>,
    pub query_values: BTreeMap<String, Vec<String>>,
}

impl RequestContext {
    pub fn new(
        method: String,
        url: String,
        headers: BTreeMap<String, String>,
        body: String,
    ) -> Self {
        Self::from_parts(
            uuid::Uuid::new_v4().to_string(),
            method,
            url,
            headers,
            Bytes::from(body.clone()),
            body,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        request_id: String,
        method: String,
        url: String,
        headers: BTreeMap<String, String>,
        body_raw: Bytes,
        body: String,
        charset: Option<Charset>,
        profile_id: Option<String>,
    ) -> Self {
        let path = url.split('?').next().unwrap_or(&url).to_string();
        let query_values = parse_query_multi(&url);
        let query = query_values
            .iter()
            .map(|(k, v)| (k.clone(), v.first().cloned().unwrap_or_default()))
            .collect();
        Self {
            request_id,
            method,
            url,
            path,
            headers,
            body,
            body_raw,
            charset,
            profile_id,
            query,
            query_values,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

/// 解析 query 为 名 -> 多值（percent-decode）
pub fn parse_query_multi(url: &str) -> BTreeMap<String, Vec<String>> {
    let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let Some(query) = url.split_once('?').map(|(_, q)| q) else {
        return result;
    };
    for pair in query.split('&').filter(|s| !s.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        result
            .entry(percent_decode(key))
            .or_default()
            .push(percent_decode(value));
    }
    result
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = from_hex(bytes[i + 1]);
                let lo = from_hex(bytes[i + 2]);
                if let (Some(hi), Some(lo)) = (hi, lo) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_request_context_parses_path_and_query() {
        let ctx = RequestContext::new(
            "GET".to_string(),
            "/api/users?id=1&page=2&name=alice+bob&encoded=%E4%B8%AD".to_string(),
            BTreeMap::new(),
            String::new(),
        );
        assert_eq!(ctx.path, "/api/users");
        assert_eq!(ctx.query.get("id"), Some(&"1".to_string()));
        assert_eq!(ctx.query.get("page"), Some(&"2".to_string()));
        assert_eq!(ctx.query.get("name"), Some(&"alice bob".to_string()));
        assert_eq!(ctx.query.get("encoded"), Some(&"中".to_string()));
        assert_eq!(ctx.query_values.get("id"), Some(&vec!["1".to_string()]));
    }

    #[test]
    fn test_request_context_handles_missing_query() {
        let ctx = RequestContext::new(
            "POST".to_string(),
            "/api/users".to_string(),
            BTreeMap::new(),
            "{}".to_string(),
        );
        assert_eq!(ctx.path, "/api/users");
        assert!(ctx.query.is_empty());
        assert_eq!(ctx.query_values.len(), 0);
    }
}
