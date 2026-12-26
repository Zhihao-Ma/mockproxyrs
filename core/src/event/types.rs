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

//! 事件采集输入、广播事件与变更事件定义

use serde::{Deserialize, Serialize};

use crate::domain::{
    MockResponseSpec, MockRule, MockServiceDetail, NacosRegistrationState, RedactionConfig,
    RequestEvent, RuleGroupSummary, Scenario,
};

/// 代理构造的事件草稿（含原始字节，供 EventService::capture 统一脱敏/截断）
#[derive(Debug, Clone)]
pub struct EventDraft {
    pub event: RequestEvent,
    pub request_body_raw: hyper::body::Bytes,
    pub response_body_raw: hyper::body::Bytes,
    pub request_content_type: Option<String>,
    pub response_content_type: Option<String>,
    pub service_redaction: Option<RedactionConfig>,
}

/// 代理/回调同步投递事件的接口（实现内部 non-blocking、不得 await）
pub trait EventSink: Send + Sync {
    fn capture(&self, draft: EventDraft);
}

/// 空实现（测试/无事件服务）
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn capture(&self, _draft: EventDraft) {}
}

/// 控制层变更广播（Tauri/MCP/未来 SSE 共用）
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChangeEvent {
    RuleUpdated {
        rule: MockRule,
        revision: u64,
    },
    RuleDeleted {
        rule_id: String,
        service_id: String,
        revision: u64,
    },
    /// 批量启用/禁用（分组或服务全部）：轻量补丁，不携带完整规则
    BatchEnabled {
        service_id: String,
        rule_ids: Vec<String>,
        enabled: bool,
        revision: u64,
    },
    /// 清空服务规则（保留分组）：轻量事件，不携带规则列表
    RulesCleared {
        service_id: String,
        revision: u64,
    },
    /// 新建规则分组
    RuleGroupCreated {
        group: RuleGroupSummary,
    },
    /// 重命名规则分组
    RuleGroupUpdated {
        group: RuleGroupSummary,
    },
    /// 删除规则分组（两种语义共用）；delete_rules=true 时 rule_ids 为被删规则
    RuleGroupDeleted {
        group_id: String,
        service_id: String,
        delete_rules: bool,
        rule_ids: Vec<String>,
        revision: u64,
    },
    ScenarioChanged {
        service_id: String,
        scenarios: Vec<Scenario>,
        revision: u64,
    },
    ServiceStateChanged {
        service: MockServiceDetail,
    },
    ServiceDeleted {
        service_id: String,
    },
    SettingsChanged {
        settings: crate::domain::AppSettingsView,
    },
    ProfilesChanged,
    NacosStateChanged {
        service_id: Option<String>,
        connection_id: Option<String>,
    },
    NacosRegistration {
        service_id: String,
        registration: NacosRegistrationState,
    },
    McpStateChanged {
        running: bool,
        port: u16,
        error: Option<String>,
    },
    EventsCleared {
        deleted: u64,
    },
}

/// 录制事件 -> 响应规格（保留编码/charset/有序重复头，REC-03）
pub fn event_to_response_spec(
    event: &RequestEvent,
) -> std::result::Result<MockResponseSpec, String> {
    let status = event
        .response_status
        .ok_or_else(|| "event has no response status".to_string())?;
    if event.response_body_omitted {
        return Err("event body was omitted during capture (raw mode or unsafe redaction)".into());
    }
    let hop_by_hop: &[&str] = &[
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "content-length",
    ];
    let mut content_type: Option<String> = None;
    let mut headers = Vec::new();
    for h in &event.response_headers {
        let lower = h.name.to_ascii_lowercase();
        if lower == "content-type" {
            if content_type.is_none() {
                content_type = Some(h.value.clone());
            }
            continue;
        }
        if hop_by_hop.contains(&lower.as_str()) {
            continue;
        }
        headers.push(h.clone());
    }
    let (body_encoding, body) = match event.response_body_encoding {
        crate::domain::BodyEncoding::Base64 => (
            crate::domain::BodyEncoding::Base64,
            event.response_body.clone().unwrap_or_default(),
        ),
        crate::domain::BodyEncoding::Text => (
            crate::domain::BodyEncoding::Text,
            event.response_body.clone().unwrap_or_default(),
        ),
    };
    let charset = match event.response_body_encoding {
        crate::domain::BodyEncoding::Text => Some(
            event
                .response_body_charset
                .unwrap_or(crate::domain::Charset::Utf8),
        ),
        crate::domain::BodyEncoding::Base64 => event.response_body_charset,
    };
    Ok(MockResponseSpec {
        kind: crate::domain::ResponseKind::Static,
        status,
        headers,
        content_type,
        charset,
        body_encoding,
        body,
    })
}
