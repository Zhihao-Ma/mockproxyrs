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

//! 事件脱敏与截断（唯一脱敏点：EventService::capture 入队前）

use base64::Engine as _;
use hyper::body::Bytes;
use serde_json::Value;

use crate::domain::{
    BodyEncoding, Charset, DEFAULT_SENSITIVE_HEADERS, HeaderEntry, LimitsSettings,
    MockResponseSpec, RedactionConfig, RedactionSettings, RequestEvent,
};
use crate::event::types::EventDraft;

/// 事件服务配置快照
#[derive(Debug, Clone)]
pub struct EventServiceConfig {
    pub limits: LimitsSettings,
    pub redaction: RedactionSettings,
    pub queue_max_count: usize,
    pub queue_max_bytes: usize,
}

impl Default for EventServiceConfig {
    fn default() -> Self {
        Self {
            limits: LimitsSettings::default(),
            redaction: RedactionSettings::default(),
            queue_max_count: 4096,
            queue_max_bytes: 64 * 1024 * 1024,
        }
    }
}

const DEFAULT_SENSITIVE_JSON_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "accesstoken",
    "refreshtoken",
    "authorization",
    "cookie",
    "set-cookie",
    "cvv",
    "pin",
    "idcard",
    "cardno",
    "bankcardno",
    "privatekey",
    "secretkey",
];

/// 合并内置默认 + 全局配置 + 服务追加的敏感 header 列表（名称统一小写）
pub fn effective_sensitive_headers(
    redaction: &RedactionSettings,
    service: Option<&RedactionConfig>,
) -> Vec<String> {
    let mut out: Vec<String> = DEFAULT_SENSITIVE_HEADERS
        .iter()
        .map(|s| s.to_string())
        .collect();
    for h in &redaction.sensitive_headers {
        let lower = h.to_ascii_lowercase();
        if !out.contains(&lower) {
            out.push(lower);
        }
    }
    if let Some(service) = service
        && let Some(extra) = &service.headers
    {
        for h in extra {
            let lower = h.to_ascii_lowercase();
            if !out.contains(&lower) {
                out.push(lower);
            }
        }
    }
    out
}

pub fn mask_headers(headers: &mut [HeaderEntry], sensitive: &[String]) {
    for h in headers.iter_mut() {
        let lower = h.name.to_ascii_lowercase();
        if sensitive.contains(&lower) && !h.value.is_empty() {
            h.value = "***".to_string();
        }
    }
}

fn is_textual_content_type(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or(content_type)
        .trim()
        .to_ascii_lowercase();
    if mime.is_empty() {
        return true;
    }
    mime.starts_with("text/")
        || mime == "application/json"
        || mime == "application/xml"
        || mime == "application/x-www-form-urlencoded"
        || mime == "application/javascript"
        || mime == "application/graphql"
        || mime == "image/svg+xml"
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
}

fn parse_charset(content_type: Option<&str>) -> Option<Charset> {
    let ct = content_type?;
    MockResponseSpec::content_type_charset(ct).ok().flatten()
}

struct ProcessedBody {
    body: Option<String>,
    encoding: BodyEncoding,
    charset: Option<Charset>,
    truncated: bool,
    omitted: bool,
}

fn truncate_utf8(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_string(), true)
}

fn collect_rules<'a>(
    redaction: &'a RedactionSettings,
    service: Option<&'a RedactionConfig>,
    service_id: &str,
) -> (Vec<String>, Vec<(String, String)>) {
    let mut json_paths = Vec::new();
    let mut regexes: Vec<(String, String)> = Vec::new();
    for rule in &redaction.body_rules {
        if rule.service_id.as_deref().is_some_and(|s| s != service_id) {
            continue;
        }
        match rule.kind {
            crate::domain::BodyRedactionKind::JsonPath => {
                json_paths.push(rule.pattern.clone());
            }
            crate::domain::BodyRedactionKind::Regex => {
                regexes.push((rule.pattern.clone(), rule.replacement.clone()));
            }
        }
    }
    if let Some(service) = service {
        json_paths.extend(service.body_json_paths.iter().cloned());
        for pattern in &service.body_regexes {
            if let Some((p, r)) = pattern.split_once("=>") {
                regexes.push((p.to_string(), r.to_string()));
            } else {
                regexes.push((pattern.clone(), "***".to_string()));
            }
        }
    }
    (json_paths, regexes)
}

fn mask_json_value(value: &mut Value, json_paths: &[String]) -> bool {
    let mut changed = false;
    if let Some(obj) = value.as_object_mut() {
        for (key, val) in obj.iter_mut() {
            let lower = key.to_ascii_lowercase();
            if DEFAULT_SENSITIVE_JSON_KEYS.contains(&lower.as_str()) && !val.is_null() {
                *val = Value::String("***".to_string());
                changed = true;
            } else if mask_json_value(val, json_paths) {
                changed = true;
            }
        }
    } else if let Some(arr) = value.as_array_mut() {
        for item in arr.iter_mut() {
            if mask_json_value(item, json_paths) {
                changed = true;
            }
        }
    }
    for path in json_paths {
        if set_json_path(value, path, Value::String("***".to_string())) {
            changed = true;
        }
    }
    changed
}

/// 支持 `$.a.b[0].c` 形式的简单 JSON 路径
fn set_json_path(value: &mut Value, path: &str, replacement: Value) -> bool {
    let mut rest = path.trim();
    if let Some(stripped) = rest.strip_prefix('$') {
        rest = stripped;
    }
    let tokens = parse_path_tokens(rest);
    if tokens.is_empty() {
        return false;
    }
    set_tokens(value, &tokens, replacement)
}

enum PathToken {
    Key(String),
    Index(usize),
}

fn parse_path_tokens(path: &str) -> Vec<PathToken> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = path.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '.' => i += 1,
            '[' => {
                i += 1;
                let mut num = String::new();
                while i < chars.len() && chars[i] != ']' {
                    num.push(chars[i]);
                    i += 1;
                }
                if i < chars.len() {
                    i += 1;
                }
                if let Ok(idx) = num.parse::<usize>() {
                    tokens.push(PathToken::Index(idx));
                }
            }
            _ => {
                let mut key = String::new();
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    key.push(chars[i]);
                    i += 1;
                }
                tokens.push(PathToken::Key(key));
            }
        }
    }
    tokens
}

fn set_tokens(value: &mut Value, tokens: &[PathToken], replacement: Value) -> bool {
    match tokens.split_first() {
        None => false,
        Some((PathToken::Key(key), rest)) => {
            if let Some(obj) = value.as_object_mut()
                && let Some(child) = obj.get_mut(key)
            {
                if rest.is_empty() {
                    *child = replacement;
                    return true;
                }
                return set_tokens(child, rest, replacement);
            }
            false
        }
        Some((PathToken::Index(index), rest)) => {
            if let Some(arr) = value.as_array_mut()
                && let Some(child) = arr.get_mut(*index)
            {
                if rest.is_empty() {
                    *child = replacement;
                    return true;
                }
                return set_tokens(child, rest, replacement);
            }
            false
        }
    }
}

fn apply_text_redaction(
    text: &str,
    is_json_content_type: bool,
    json_paths: &[String],
    regexes: &[(String, String)],
) -> String {
    let mut current = text.to_string();
    // JSON 默认敏感字段 + 路径规则
    let looks_json = is_json_content_type
        || current.trim_start().starts_with('{')
        || current.trim_start().starts_with('[');
    if looks_json
        && let Ok(mut value) = serde_json::from_str::<Value>(&current)
        && mask_json_value(&mut value, json_paths)
        && let Ok(serialized) = serde_json::to_string(&value)
    {
        current = serialized;
    }
    // 正则替换
    for (pattern, replacement) in regexes {
        if let Ok(re) = regex::Regex::new(pattern) {
            current = re.replace_all(&current, replacement.as_str()).into_owned();
        }
    }
    current
}

fn decode_with_charset_strict(bytes: &[u8], charset: Option<Charset>) -> Option<String> {
    match charset {
        Some(Charset::Utf8) | None => String::from_utf8(bytes.to_vec()).ok(),
        Some(Charset::Gbk) => crate::mock::crypto::decode_charset(bytes, "gbk").ok(),
        Some(Charset::Gb18030) => crate::mock::crypto::decode_charset(bytes, "gb18030").ok(),
    }
}

fn encode_with_charset(text: &str, charset: Option<Charset>) -> Option<Vec<u8>> {
    match charset {
        Some(Charset::Utf8) | None => Some(text.as_bytes().to_vec()),
        Some(Charset::Gbk) => crate::mock::crypto::encode_charset(text, "gbk").ok(),
        Some(Charset::Gb18030) => crate::mock::crypto::encode_charset(text, "gb18030").ok(),
    }
}

fn process_body(
    raw: &Bytes,
    content_type: Option<&str>,
    service_id: &str,
    service_redaction: Option<&RedactionConfig>,
    config: &EventServiceConfig,
    raw_mode: bool,
) -> ProcessedBody {
    let charset = parse_charset(content_type);
    let max_decoded = config.limits.event_max_redaction_bytes;
    let max_body = config.limits.event_max_body_bytes;
    if raw.len() > max_decoded {
        return ProcessedBody {
            body: None,
            encoding: BodyEncoding::Text,
            charset,
            truncated: true,
            omitted: true,
        };
    }
    if raw.is_empty() {
        return ProcessedBody {
            body: Some(String::new()),
            encoding: BodyEncoding::Text,
            charset: Some(Charset::Utf8),
            truncated: false,
            omitted: false,
        };
    }
    let is_textual = content_type.map(is_textual_content_type).unwrap_or(true);
    let is_multibyte_charset = matches!(charset, Some(Charset::Gbk) | Some(Charset::Gb18030));
    let valid_utf8 = std::str::from_utf8(raw).is_ok();

    let use_text_path = !is_multibyte_charset && is_textual && valid_utf8;

    if use_text_path {
        let text = std::str::from_utf8(raw).expect("validated utf8");
        let (json_paths, regexes) = collect_rules(&config.redaction, service_redaction, service_id);
        let redacted = if raw_mode {
            text.to_string()
        } else {
            apply_text_redaction(
                text,
                content_type
                    .map(|ct| ct.to_ascii_lowercase().contains("json"))
                    .unwrap_or(false),
                &json_paths,
                &regexes,
            )
        };
        let (body, truncated) = truncate_utf8(&redacted, max_body);
        ProcessedBody {
            body: Some(body),
            encoding: BodyEncoding::Text,
            charset: Some(Charset::Utf8),
            truncated,
            omitted: false,
        }
    } else {
        // base64 路径
        if raw_mode {
            let truncated = raw.len() > max_body;
            let bytes = if truncated {
                &raw[..max_body]
            } else {
                &raw[..]
            };
            return ProcessedBody {
                body: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
                encoding: BodyEncoding::Base64,
                charset,
                truncated,
                omitted: false,
            };
        }
        let (json_paths, regexes) = collect_rules(&config.redaction, service_redaction, service_id);
        let is_json_ct = content_type
            .map(|ct| ct.to_ascii_lowercase().contains("json"))
            .unwrap_or(false);
        let has_body_rules = !json_paths.is_empty() || !regexes.is_empty() || is_json_ct;
        let decoded = decode_with_charset_strict(raw, charset);
        match decoded {
            Some(text) if has_body_rules => {
                let redacted = apply_text_redaction(&text, is_json_ct, &json_paths, &regexes);
                let Some(encoded) = encode_with_charset(&redacted, charset) else {
                    return ProcessedBody {
                        body: None,
                        encoding: BodyEncoding::Base64,
                        charset,
                        truncated: false,
                        omitted: true,
                    };
                };
                let truncated = encoded.len() > max_body;
                let bytes = if truncated {
                    &encoded[..max_body]
                } else {
                    &encoded[..]
                };
                ProcessedBody {
                    body: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
                    encoding: BodyEncoding::Base64,
                    charset,
                    truncated,
                    omitted: false,
                }
            }
            Some(text) => {
                // 可解码但无需脱敏：保留原始字节（避免格式改写）
                let _ = text;
                let truncated = raw.len() > max_body;
                let bytes = if truncated {
                    &raw[..max_body]
                } else {
                    &raw[..]
                };
                ProcessedBody {
                    body: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
                    encoding: BodyEncoding::Base64,
                    charset,
                    truncated,
                    omitted: false,
                }
            }
            None => {
                if has_body_rules {
                    ProcessedBody {
                        body: None,
                        encoding: BodyEncoding::Base64,
                        charset,
                        truncated: false,
                        omitted: true,
                    }
                } else {
                    let truncated = raw.len() > max_body;
                    let bytes = if truncated {
                        &raw[..max_body]
                    } else {
                        &raw[..]
                    };
                    ProcessedBody {
                        body: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
                        encoding: BodyEncoding::Base64,
                        charset,
                        truncated,
                        omitted: false,
                    }
                }
            }
        }
    }
}

/// capture 入口的同步处理：字符集/编码归类 + 脱敏 + 截断
pub fn process_draft(draft: EventDraft, config: &EventServiceConfig) -> RequestEvent {
    let EventDraft {
        mut event,
        request_body_raw,
        response_body_raw,
        request_content_type,
        response_content_type,
        service_redaction,
    } = draft;
    let service = service_redaction.as_ref();
    let raw_mode = config.redaction.raw_mode
        && config.redaction.raw_mode_acknowledged
        && service.and_then(|s| s.raw_mode) != Some(false);
    if !raw_mode {
        let sensitive = effective_sensitive_headers(&config.redaction, service);
        mask_headers(&mut event.request_headers, &sensitive);
        mask_headers(&mut event.response_headers, &sensitive);
    }
    let req = process_body(
        &request_body_raw,
        request_content_type.as_deref(),
        &event.service_id,
        service,
        config,
        raw_mode,
    );
    event.request_body = req.body;
    event.request_body_encoding = req.encoding;
    event.request_body_charset = req.charset;
    event.request_body_truncated = req.truncated;
    event.request_body_omitted = req.omitted;

    let resp = process_body(
        &response_body_raw,
        response_content_type.as_deref(),
        &event.service_id,
        service,
        config,
        raw_mode,
    );
    event.response_body = resp.body;
    event.response_body_encoding = resp.encoding;
    event.response_body_charset = resp.charset;
    event.response_body_truncated = resp.truncated;
    event.response_body_omitted = resp.omitted;
    event.redacted = !raw_mode;
    event
}

/// MCP/导出的安全投影：永不返回 raw 明文 body
pub fn mcp_safe_view(
    event: &RequestEvent,
    config: &EventServiceConfig,
    service_redaction: Option<&RedactionConfig>,
) -> RequestEvent {
    let mut out = event.clone();
    let sensitive = effective_sensitive_headers(&config.redaction, service_redaction);
    mask_headers(&mut out.request_headers, &sensitive);
    mask_headers(&mut out.response_headers, &sensitive);
    if !event.redacted {
        out.request_body = None;
        out.response_body = None;
        out.request_body_omitted = !event.request_body.as_deref().unwrap_or("").is_empty();
        out.response_body_omitted = !event.response_body.as_deref().unwrap_or("").is_empty();
        out.redacted = true;
    }
    out
}

/// 估算事件队列预算（字节）
pub fn estimate_event_bytes(event: &RequestEvent) -> usize {
    let base = 512;
    let headers = event
        .request_headers
        .iter()
        .chain(event.response_headers.iter())
        .map(|h| h.name.len() + h.value.len() + 8)
        .sum::<usize>();
    base + headers
        + event.request_body.as_ref().map(String::len).unwrap_or(0)
        + event.response_body.as_ref().map(String::len).unwrap_or(0)
        + event.error_message.as_ref().map(String::len).unwrap_or(0)
        + event
            .unmatched_reason
            .as_ref()
            .map(String::len)
            .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{EventDirection, RequestEvent};

    fn event_with_headers() -> RequestEvent {
        let mut e = RequestEvent::new("s1".into(), "Demo".into(), "POST".into(), "/api".into());
        e.request_headers = vec![
            HeaderEntry::new("Authorization", "Bearer abc"),
            HeaderEntry::new("Set-Cookie", "a=1"),
            HeaderEntry::new("Set-Cookie", "b=2"),
            HeaderEntry::new("X-Trace", "trace"),
        ];
        e.response_headers = vec![
            HeaderEntry::new("set-cookie", "s=1"),
            HeaderEntry::new("set-cookie", "s=2"),
        ];
        e.direction = EventDirection::Inbound;
        e
    }

    #[test]
    fn test_process_draft_masks_duplicate_headers_and_json_body() {
        let mut e = event_with_headers();
        e.response_status = Some(200);
        let draft = EventDraft {
            event: e,
            request_body_raw: Bytes::from_static(
                br#"{"password":"p","user":"alice","nested":{"token":"t"}}"#,
            ),
            response_body_raw: Bytes::from_static(br#"{"ok":true}"#),
            request_content_type: Some("application/json".into()),
            response_content_type: Some("application/json".into()),
            service_redaction: None,
        };
        let out = process_draft(draft, &EventServiceConfig::default());
        assert_eq!(out.request_headers[0].value, "***");
        assert_eq!(out.response_headers.len(), 2);
        assert_eq!(out.response_headers[0].value, "***");
        assert_eq!(out.response_headers[1].value, "***");
        let body = out.request_body.unwrap();
        assert!(body.contains("\"password\":\"***\""));
        assert!(body.contains("\"user\":\"alice\""));
        assert!(body.contains("\"token\":\"***\""));
        assert!(out.redacted);
    }

    #[test]
    fn test_gbk_body_preserved_as_base64_with_charset() {
        let e = RequestEvent::new("s1".into(), "Demo".into(), "GET".into(), "/x".into());
        let raw = crate::mock::crypto::encode_charset("中文", "gbk").unwrap();
        let draft = EventDraft {
            event: e,
            request_body_raw: Bytes::new(),
            response_body_raw: Bytes::from(raw.clone()),
            request_content_type: None,
            response_content_type: Some("application/xml;charset=GBK".into()),
            service_redaction: None,
        };
        let out = process_draft(draft, &EventServiceConfig::default());
        assert_eq!(out.response_body_encoding, BodyEncoding::Base64);
        assert_eq!(out.response_body_charset, Some(Charset::Gbk));
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(out.response_body.unwrap())
            .unwrap();
        assert_eq!(decoded, raw);
    }

    #[test]
    fn test_oversize_body_omitted() {
        let e = RequestEvent::new("s1".into(), "Demo".into(), "GET".into(), "/x".into());
        let mut cfg = EventServiceConfig::default();
        cfg.limits.event_max_redaction_bytes = 4;
        let draft = EventDraft {
            event: e,
            request_body_raw: Bytes::from_static(b"12345"),
            response_body_raw: Bytes::new(),
            request_content_type: Some("text/plain".into()),
            response_content_type: None,
            service_redaction: None,
        };
        let out = process_draft(draft, &cfg);
        assert!(out.request_body_omitted);
        assert!(out.request_body.is_none());
        assert!(out.request_body_truncated);
    }
}
