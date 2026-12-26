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

//! 控制层稳定错误模型

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::MockproxyrsError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ControlError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    #[serde(default)]
    pub retryable: bool,
}

impl ControlError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
            retryable: false,
        }
    }
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }
    pub fn validation(message: impl Into<String>, details: Option<Value>) -> Self {
        Self {
            code: "VALIDATION_FAILED".into(),
            message: message.into(),
            details,
            retryable: false,
        }
    }
    pub fn field(field: &str, message: impl Into<String>) -> Self {
        Self::validation(
            message.into(),
            Some(json!({ "errors": [{ "field": field, "message": "invalid" }] })),
        )
    }
    pub fn not_found(kind: &str, id: &str) -> Self {
        let code = match kind {
            "service" => "SERVICE_NOT_FOUND",
            "rule" => "RULE_NOT_FOUND",
            "variant" => "VARIANT_NOT_FOUND",
            "scenario" => "SCENARIO_NOT_FOUND",
            "profile" => "PROFILE_NOT_FOUND",
            "key_ref" => "KEY_REF_NOT_FOUND",
            "connection" => "NACOS_CONNECTION_NOT_FOUND",
            "event" => "EVENT_NOT_FOUND",
            _ => "NOT_FOUND",
        };
        Self::new(code, format!("{} not found: {}", kind, id))
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new("CONFLICT", message)
    }
    pub fn revision_conflict(service_id: &str, expected: u64, current: u64) -> Self {
        Self::new(
            "REVISION_CONFLICT",
            format!(
                "service {} revision changed: expected {}, current {}",
                service_id, expected, current
            ),
        )
        .with_details(json!({
            "serviceId": service_id,
            "expectedRevision": expected,
            "currentRevision": current,
        }))
    }
    pub fn to_json_string(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            format!(
                "{{\"code\":\"INTERNAL_ERROR\",\"message\":\"{}\"}}",
                self.code
            )
        })
    }
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ControlError {}

pub type ControlResult<T> = std::result::Result<T, ControlError>;

impl From<crate::mock::crypto::HostError> for ControlError {
    fn from(e: crate::mock::crypto::HostError) -> Self {
        Self::new(e.code, e.message)
    }
}

impl From<MockproxyrsError> for ControlError {
    fn from(e: MockproxyrsError) -> Self {
        match e {
            MockproxyrsError::NotFound(msg) => {
                let lower = msg.to_ascii_lowercase();
                let code = if lower.contains("rule group") {
                    "RULE_GROUP_NOT_FOUND"
                } else if lower.contains("rule") {
                    "RULE_NOT_FOUND"
                } else if lower.contains("variant") {
                    "VARIANT_NOT_FOUND"
                } else if lower.contains("scenario") {
                    "SCENARIO_NOT_FOUND"
                } else if lower.contains("service") {
                    "SERVICE_NOT_FOUND"
                } else if lower.contains("event") {
                    "EVENT_NOT_FOUND"
                } else if lower.contains("connection") {
                    "NACOS_CONNECTION_NOT_FOUND"
                } else if lower.contains("profile") {
                    "PROFILE_NOT_FOUND"
                } else if lower.contains("key") {
                    "KEY_REF_NOT_FOUND"
                } else {
                    "NOT_FOUND"
                };
                Self::new(code, msg)
            }
            MockproxyrsError::AlreadyExists(msg) => Self::new("ALREADY_EXISTS", msg),
            MockproxyrsError::Validation(msg) => Self::validation(msg, None),
            MockproxyrsError::InvalidAddress(msg) => Self::new("INVALID_ADDRESS", msg),
            MockproxyrsError::Config(msg) => {
                if let Some((code, rest)) = split_code_prefix(&msg) {
                    Self::new(code, rest)
                } else {
                    Self::validation(msg, None)
                }
            }
            MockproxyrsError::Parse(msg) => Self::new("IMPORT_PARSE_ERROR", msg),
            MockproxyrsError::Database(msg) => Self::new("DATABASE_ERROR", msg),
            MockproxyrsError::Script(msg) => Self::new("INVALID_SCRIPT", msg),
            MockproxyrsError::ScriptTimeout(msg) => Self::new("SCRIPT_TIMEOUT", msg),
            MockproxyrsError::ScriptBusy(msg) => Self::new("SCRIPT_BUSY", msg),
            MockproxyrsError::InvalidResponse(msg) => Self::new("INVALID_RESPONSE", msg),
            MockproxyrsError::InvalidArgument(msg) => Self::new("INVALID_ARGUMENT", msg),
            MockproxyrsError::Crypto(msg) => Self::new("CRYPTO_FAILED", msg),
            MockproxyrsError::KeyRefNotFound(msg) => Self::new("KEY_REF_NOT_FOUND", msg),
            MockproxyrsError::SecretNotFound(msg) => Self::new("SECRET_NOT_FOUND", msg),
            MockproxyrsError::UnsupportedAlgorithm(msg) => Self::new("UNSUPPORTED_ALGORITHM", msg),
            MockproxyrsError::UnsupportedKeyFormat(msg) => Self::new("UNSUPPORTED_KEY_FORMAT", msg),
            MockproxyrsError::InvalidPkcs12(msg) => Self::new("INVALID_PKCS12", msg),
            MockproxyrsError::ServiceAlreadyRunning(msg) => {
                Self::new("SERVICE_ALREADY_RUNNING", msg)
            }
            MockproxyrsError::ServiceNotRunning(msg) => Self::new("SERVICE_NOT_RUNNING", msg),
            other => Self::new("INTERNAL_ERROR", other.to_string()),
        }
    }
}

fn split_code_prefix(msg: &str) -> Option<(String, String)> {
    const KNOWN: &[&str] = &[
        "EVENT_QUERY_INVALID",
        "VALIDATION_FAILED",
        "INVALID_RESPONSE",
        "RESPONSE_CONFLICT",
        "INVALID_REGEX",
        "INVALID_METHOD",
        "INVALID_HEADER",
        "INVALID_CONDITION",
        "INVALID_FAULT",
        "RULE_REQUIRES_MODE_CHOICE",
        "LEGACY_FIELD_REMOVED",
        "DEFAULT_SCENARIO_IMMUTABLE",
        "SCENARIO_NOT_EMPTY",
        "SCENARIO_ACTIVE_DELETE_REQUIRES_FALLBACK",
        "SCENARIO_NAME_CONFLICT",
        "PROFILE_IN_USE",
        "KEY_REF_SECRET_REQUIRED",
        "IMPORT_PARSE_ERROR",
        "IMPORT_VALIDATION_FAILED",
        "IMPORT_CONFLICT",
        "UNSUPPORTED_SCHEMA_VERSION",
        "SECRET_FIELD_FORBIDDEN",
        "NACOS_INVALID_SERVER_ADDR",
        "NACOS_CREDENTIALS_MISSING",
        "NACOS_AUTH_FAILED",
        "NACOS_UNREACHABLE",
        "NACOS_TIMEOUT",
        "MCP_ALREADY_RUNNING",
        "MCP_NOT_RUNNING",
        "MCP_PORT_IN_USE",
        "KEY_REF_SECRET_REQUIRED",
    ];
    for code in KNOWN {
        if let Some(rest) = msg.strip_prefix(&format!("{}:", code)) {
            return Some((code.to_string(), rest.trim().to_string()));
        }
        if let Some(rest) = msg.strip_prefix(&format!("{} ", code)) {
            return Some((code.to_string(), rest.trim().to_string()));
        }
    }
    None
}
