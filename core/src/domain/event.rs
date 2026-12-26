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

//! 请求事件模型（REC-01~07）

use serde::{Deserialize, Serialize};

use super::response::{BodyEncoding, Charset, HeaderEntry};
use super::rule::RuleMode;
use super::service::now_ms;

pub const EVENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum EventDirection {
    #[default]
    Inbound,
    Callback,
}

/// 一次经过代理（或回调）的请求/响应事件
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RequestEvent {
    pub id: String,
    pub request_id: String,
    #[serde(default)]
    pub direction: EventDirection,
    pub service_id: String,
    pub service_name: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub scenario_id: Option<String>,
    #[serde(default)]
    pub scenario_name: Option<String>,
    #[serde(default)]
    pub matched_rule_id: Option<String>,
    #[serde(default)]
    pub matched_rule_name: Option<String>,
    #[serde(default)]
    pub matched_variant_id: Option<String>,
    #[serde(default)]
    pub mode: Option<RuleMode>,
    #[serde(default)]
    pub is_mock: bool,
    #[serde(default)]
    pub forwarded: bool,
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub request_headers: Vec<HeaderEntry>,
    #[serde(default)]
    pub request_body: Option<String>,
    #[serde(default)]
    pub request_body_encoding: BodyEncoding,
    #[serde(default)]
    pub request_body_charset: Option<Charset>,
    #[serde(default)]
    pub request_body_truncated: bool,
    #[serde(default)]
    pub request_body_omitted: bool,
    #[serde(default)]
    pub response_status: Option<u16>,
    #[serde(default)]
    pub response_headers: Vec<HeaderEntry>,
    #[serde(default)]
    pub response_body: Option<String>,
    #[serde(default)]
    pub response_body_encoding: BodyEncoding,
    #[serde(default)]
    pub response_body_charset: Option<Charset>,
    #[serde(default)]
    pub response_body_truncated: bool,
    #[serde(default)]
    pub response_body_omitted: bool,
    #[serde(default)]
    pub response_source: Option<String>,
    #[serde(default)]
    pub upstream_address: Option<String>,
    #[serde(default)]
    pub upstream_status: Option<u16>,
    #[serde(default)]
    pub upstream_duration_ms: Option<u64>,
    #[serde(default)]
    pub upstream_error: Option<String>,
    #[serde(default)]
    pub total_duration_ms: u64,
    #[serde(default)]
    pub fault_type: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub match_reason: Option<String>,
    #[serde(default)]
    pub unmatched_reason: Option<String>,
    #[serde(default)]
    pub is_recording: bool,
    #[serde(default)]
    pub redacted: bool,
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub completed_at_ms: i64,
}

fn default_schema_version() -> u32 {
    EVENT_SCHEMA_VERSION
}

impl RequestEvent {
    pub fn new(service_id: String, service_name: String, method: String, url: String) -> Self {
        let now = now_ms();
        let path = url.split('?').next().unwrap_or(&url).to_string();
        let query = url
            .split_once('?')
            .map(|(_, q)| q.to_string())
            .unwrap_or_default();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            request_id: uuid::Uuid::new_v4().to_string(),
            direction: EventDirection::Inbound,
            service_id,
            service_name,
            profile_id: None,
            scenario_id: None,
            scenario_name: None,
            matched_rule_id: None,
            matched_rule_name: None,
            matched_variant_id: None,
            mode: None,
            is_mock: false,
            forwarded: false,
            method,
            url,
            path,
            query,
            request_headers: Vec::new(),
            request_body: None,
            request_body_encoding: BodyEncoding::Text,
            request_body_charset: None,
            request_body_truncated: false,
            request_body_omitted: false,
            response_status: None,
            response_headers: Vec::new(),
            response_body: None,
            response_body_encoding: BodyEncoding::Text,
            response_body_charset: None,
            response_body_truncated: false,
            response_body_omitted: false,
            response_source: None,
            upstream_address: None,
            upstream_status: None,
            upstream_duration_ms: None,
            upstream_error: None,
            total_duration_ms: 0,
            fault_type: None,
            error_code: None,
            error_message: None,
            match_reason: None,
            unmatched_reason: None,
            is_recording: false,
            redacted: true,
            schema_version: EVENT_SCHEMA_VERSION,
            created_at_ms: now,
            completed_at_ms: now,
        }
    }

    pub fn new_callback(
        service_id: String,
        service_name: String,
        method: String,
        url: String,
    ) -> Self {
        let mut event = Self::new(service_id, service_name, method, url);
        event.direction = EventDirection::Callback;
        event
    }
}

/// 事件查询过滤条件（query / count / clear / export 共用）
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EventFilter {
    #[serde(default)]
    pub service_id: Option<String>,
    #[serde(default)]
    pub rule_id: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub is_recording: Option<bool>,
    #[serde(default)]
    pub direction: Option<EventDirection>,
    #[serde(default)]
    pub unmatched_reason: Option<String>,
    #[serde(default)]
    pub from_ms: Option<i64>,
    #[serde(default)]
    pub to_ms: Option<i64>,
}

/// 事件分页查询
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EventQuery {
    #[serde(flatten)]
    pub filter: EventFilter,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EventPage {
    pub items: Vec<RequestEvent>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub has_more: bool,
    #[serde(default)]
    pub total: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EventStats {
    pub queued: usize,
    pub queued_bytes: usize,
    pub dropped: u64,
    pub persisted: u64,
    pub store_errors: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_event_new_parses_path_and_query() {
        let event = RequestEvent::new("s1".into(), "svc".into(), "GET".into(), "/api/x?a=1".into());
        assert_eq!(event.path, "/api/x");
        assert_eq!(event.query, "a=1");
        assert_eq!(event.schema_version, EVENT_SCHEMA_VERSION);
        assert!(event.redacted);
    }
}
